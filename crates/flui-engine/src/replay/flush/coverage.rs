//! Destination-sensitive primitive replay with independent geometric coverage.
use super::{
    GpuReplay, GradientMesh, OpenPass,
    ordered::{
        PreparedSegment, QuadReplayState, ensure_gradients, gradient_arena, gradient_run,
        scissor_covers_clip,
    },
    path_meshes::ResidentGeometry,
    scissor_texels,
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
    record::{
        clip_chain::ClipChain,
        command_ir::{DrawRun, DrawSegment, RecordedRun, ScissorRect},
    },
    replay::{
        ReplayContext,
        clip::MaskFootprint,
        portable_coverage::PreparedCoverage,
        sample_pass::{PassGpu, RenderTargetPass as _, TessellatedEdges},
    },
    resources::GpuResources,
};
use flui_painting::paint::BlendMode;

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
        // All gradient shaders apply SDF edge AA, including zero-radius
        // rectangles. Neither corner radii nor the clip chain can rule out
        // partial coverage; Paint::anti_alias is not carried by gradient
        // instances.
        gradient => segment
            .gradient_spans(gradient)
            .any(|(_, span)| needs_portable(device, span.blend)),
    }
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

/// The uniform an isolation pipeline maps `region` of a `viewport` onto its
/// whole attachment with.
fn crop_mapping(region: TexelRect, viewport: (u32, u32)) -> [f32; 8] {
    [
        region.x() as f32,
        region.y() as f32,
        region.width() as f32,
        region.height() as f32,
        viewport.0 as f32,
        viewport.1 as f32,
        0.0,
        0.0,
    ]
}

fn mapping_binding(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    region: TexelRect,
    viewport: (u32, u32),
    resources: &mut GpuResources,
) -> wgpu::BindGroup {
    let data = crop_mapping(region, viewport);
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
    let data = crop_mapping(region, viewport);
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
    scratch: &'a PreparedCoverage<'a>,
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
    let mut pass = if let Some(view) = &depth_view {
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
    pass.step_single_coverage(
        PassDepth::single_coverage(pass.stroke_depth()),
        (crop.region.width(), crop.region.height()),
    );
    pass.set_scissor(crop.scissor.addressed_from(crop.region));
    pass
}

impl GpuReplay {
    /// Draws `segment.runs[index]`, whose draws isolate their coverage from
    /// their colour where the blend reads the destination: each such draw
    /// into a scratch of its own, and the rest in passes of the native blend.
    pub(super) fn flush_coverage_run(
        &mut self,
        inputs: &PreparedSegment<'_>,
        index: usize,
        ctx: &mut ReplayContext<'_>,
        target: RenderTarget<'_>,
    ) -> Result<()> {
        let segment = inputs.segment;
        let RecordedRun {
            kind: run, clip, ..
        } = &segment.runs[index];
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
                    ctx.viewport_size,
                    *scissor,
                    self.attachment_origin,
                ) else {
                    continue;
                };
                // The draw's own tile: a tiled image's entry holds one view per
                // tile, and its `view` is the first tile's.
                let Some((texture, range)) = ctx
                    .resources
                    .texture_cache_mut()
                    .get_at(key, *generation)
                    .and_then(|cached| {
                        let view = cached.tile_view(key.tile())?.clone();
                        Some((view, cached.range.clone()))
                    })
                else {
                    continue;
                };
                let scratch = PreparedCoverage::prepare(
                    ctx.device,
                    ctx.resources,
                    target,
                    crop.region,
                    ctx.encoder,
                )?;
                let bytes = bytemuck::bytes_of(instance);
                if let Err(err) = ctx
                    .resources
                    .reserve_prepared(crate::device::domain::PreparedCost::objects(2))
                {
                    scratch.release(ctx.resources.layer_texture_pool_mut());
                    return Err(err);
                }
                let buffer = ctx
                    .resources
                    .buffer_pool_mut()
                    .acquire_vertex_buffer_with_belt(
                        ctx.device,
                        ctx.encoder.untallied(),
                        "Isolated image quad",
                        bytes,
                    )
                    .clone();
                ctx.resources.count_bind_group_creation();
                let texture_binding = crate::pipelines::textures::texture_bind_group(
                    ctx.device,
                    &ctx.pipelines.texture_bind_group_layout,
                    "Isolated image source",
                    (self.image_sampler.bind(), &texture),
                    range
                        .as_ref()
                        .unwrap_or_else(|| ctx.resources.texture_cache().sdr_range()),
                );
                let filter_binding = match filter
                    .map(|filter| {
                        filter.prepare_bind_group(
                            ctx.device,
                            &ctx.pipelines.image_filter_layout,
                            ctx.resources,
                        )
                    })
                    .transpose()
                {
                    Ok(binding) => binding,
                    Err(err) => {
                        scratch.release(ctx.resources.layer_texture_pool_mut());
                        return Err(err);
                    }
                };
                let (mapping_layout, pipeline) = ctx
                    .pipelines
                    .image_isolation(ctx.device, filter_binding.is_some());
                let mapping = image_isolation_binding(
                    ctx.device,
                    mapping_layout,
                    &segment.clip_table,
                    crop.region,
                    ctx.viewport_size,
                    ctx.resources,
                );
                {
                    let mut pass = isolation_pass(
                        ctx.encoder,
                        ctx.resources,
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
                    self.bind_unit_quad(&mut pass);
                    pass.set_vertex_buffer(1, buffer.slice(..));
                    pass.draw_indexed(0..6, 0, 0..1);
                }
                scratch.composite(
                    ctx.pipelines.portable_coverage(ctx.device),
                    ctx.device,
                    ctx.resources,
                    ctx.encoder,
                    *mode,
                    crop.scissor,
                )?;
            }
            return Ok(());
        }
        if let DrawRun::Tess(range) = run {
            let Some(tess) = inputs.tess else {
                return Ok(());
            };
            for index in range.clone() {
                let batch = &segment.tess_batches[index];
                let mode = batch.pipeline_key.blend_mode();
                if !needs_portable(ctx.device, mode) {
                    self.draw_native_run(
                        inputs,
                        &DrawRun::Tess(index..index + 1),
                        clip,
                        ctx,
                        target,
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
                    ctx.viewport_size,
                    batch.scissor,
                    self.attachment_origin,
                ) else {
                    continue;
                };
                let region = crop.region;
                let scratch = PreparedCoverage::prepare(
                    ctx.device,
                    ctx.resources,
                    target,
                    region,
                    ctx.encoder,
                )?;
                let mapping = mapping_binding(
                    ctx.device,
                    ctx.pipelines
                        .shape_cache_mut()
                        .isolation_bind_group_layout(),
                    region,
                    ctx.viewport_size,
                    ctx.resources,
                );
                {
                    let mut pass = isolation_pass(
                        ctx.encoder,
                        ctx.resources,
                        &scratch,
                        &crop,
                        batch.single_coverage,
                    );
                    let stroke_depth = pass.stroke_depth();
                    ctx.pipelines
                        .ensure_shape_isolation(ctx.device, stroke_depth);
                    pass.set_pipeline(ctx.pipelines.shape_cache_mut().isolation(stroke_depth));
                    pass.set_bind_group(0, &self.viewport_bind_group, &[]);
                    tess.clips.bind(index, &mut pass);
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
                    ctx.pipelines.portable_coverage(ctx.device),
                    ctx.device,
                    ctx.resources,
                    ctx.encoder,
                    mode,
                    crop.scissor,
                )?;
            }
            return Ok(());
        }
        if let DrawRun::ResidentMesh(range) = run {
            let Some(resident) = inputs.resident_meshes else {
                return Ok(());
            };
            for index in range.clone() {
                let batch = &segment.resident_mesh_batches[index];
                let mode = batch.pipeline_key.blend_mode();
                if !needs_portable(ctx.device, mode) {
                    self.draw_native_run(
                        inputs,
                        &DrawRun::ResidentMesh(index..index + 1),
                        clip,
                        ctx,
                        target,
                    )?;
                    continue;
                }
                let Some(positions) = resident.positions(batch) else {
                    continue;
                };
                let points = segment
                    .mesh_instances(batch)
                    .iter()
                    .flat_map(|draw| positions.iter().map(|&position| draw.place(position)));
                let Some(crop) = crop(
                    points,
                    self.uniform_size,
                    ctx.viewport_size,
                    batch.scissor,
                    self.attachment_origin,
                ) else {
                    continue;
                };
                let Some(geometry) = resident.geometry(index, batch) else {
                    continue;
                };
                let region = crop.region;
                let scratch = PreparedCoverage::prepare(
                    ctx.device,
                    ctx.resources,
                    target,
                    region,
                    ctx.encoder,
                )?;
                let shapes = match geometry {
                    ResidentGeometry::Mesh { .. } => ctx.pipelines.resident_shape_cache_mut(),
                    ResidentGeometry::Baked { .. } => ctx.pipelines.shape_cache_mut(),
                };
                let mapping = mapping_binding(
                    ctx.device,
                    shapes.isolation_bind_group_layout(),
                    region,
                    ctx.viewport_size,
                    ctx.resources,
                );
                {
                    let mut pass = isolation_pass(
                        ctx.encoder,
                        ctx.resources,
                        &scratch,
                        &crop,
                        batch.single_coverage,
                    );
                    let stroke_depth = pass.stroke_depth();
                    pass.set_pipeline(match geometry {
                        ResidentGeometry::Mesh { .. } => {
                            ctx.pipelines
                                .ensure_resident_shape_isolation(ctx.device, stroke_depth);
                            ctx.pipelines
                                .resident_shape_cache_mut()
                                .isolation(stroke_depth)
                        }
                        ResidentGeometry::Baked { .. } => {
                            ctx.pipelines
                                .ensure_shape_isolation(ctx.device, stroke_depth);
                            ctx.pipelines.shape_cache_mut().isolation(stroke_depth)
                        }
                    });
                    pass.set_bind_group(0, &self.viewport_bind_group, &[]);
                    resident.clips.bind(index, &mut pass);
                    pass.set_bind_group(2, &mapping, &[]);
                    match geometry {
                        ResidentGeometry::Mesh { mesh, instances } => {
                            pass.set_vertex_buffer(0, mesh.positions.slice(..));
                            pass.set_vertex_buffer(1, instances.slice(..));
                            pass.set_index_buffer(
                                mesh.indices.slice(..),
                                wgpu::IndexFormat::Uint32,
                            );
                            pass.draw_indexed(0..mesh.index_count, 0, batch.instances());
                        }
                        ResidentGeometry::Baked {
                            vertex_buffer,
                            index_buffer,
                            indices,
                        } => {
                            pass.set_vertex_buffer(0, vertex_buffer.slice(..));
                            pass.set_index_buffer(
                                index_buffer.slice(..),
                                wgpu::IndexFormat::Uint32,
                            );
                            pass.draw_indexed(indices, 0, 0..1);
                        }
                    }
                }
                scratch.composite(
                    ctx.pipelines.portable_coverage(ctx.device),
                    ctx.device,
                    ctx.resources,
                    ctx.encoder,
                    mode,
                    crop.scissor,
                )?;
            }
            return Ok(());
        }
        let Some((kind, slot)) = gradient_arena(run) else {
            return Ok(());
        };
        let (Some(buffer), Some(stops)) = (&inputs.buffers[slot], inputs.stop_binding) else {
            return Ok(());
        };
        for (piece, run) in segment.gradient_spans(run) {
            // Isolation is per instance: a shared mode does not make overlapping
            // operations one operator. Native runs retain their instancing.
            if !needs_portable(ctx.device, run.blend) {
                self.draw_native_run(inputs, &gradient_run(kind, piece), clip, ctx, target)?;
                continue;
            }
            for index in piece {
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
                    ctx.viewport_size,
                    run.scissor,
                    self.attachment_origin,
                ) else {
                    continue;
                };
                let region = crop.region;
                let scratch = PreparedCoverage::prepare(
                    ctx.device,
                    ctx.resources,
                    target,
                    region,
                    ctx.encoder,
                )?;
                ctx.pipelines
                    .ensure_gradient_isolation(ctx.device, kind, StrokeDepth::Absent);
                let mapping = image_isolation_binding(
                    ctx.device,
                    ctx.pipelines.gradients.isolation_bind_group_layout(),
                    &segment.clip_table,
                    region,
                    ctx.viewport_size,
                    ctx.resources,
                );
                {
                    let mut pass = isolation_pass(
                        ctx.encoder,
                        ctx.resources,
                        &scratch,
                        &crop,
                        run.single_coverage,
                    );
                    let stroke_depth = pass.stroke_depth();
                    ctx.pipelines
                        .ensure_gradient_isolation(ctx.device, kind, stroke_depth);
                    pass.set_pipeline(ctx.pipelines.gradients.isolation(kind, stroke_depth));
                    pass.set_bind_group(0, &self.viewport_bind_group, &[]);
                    pass.set_bind_group(1, stops, &[]);
                    pass.set_bind_group(2, &mapping, &[]);
                    pass.set_vertex_buffer(1, buffer.slice(..));
                    let indices = self.bind_gradient_geometry(&mut pass, run, inputs.gradient_mesh);
                    pass.draw_indexed(indices, 0, index as u32..index as u32 + 1);
                }
                scratch.composite(
                    ctx.pipelines.portable_coverage(ctx.device),
                    ctx.device,
                    ctx.resources,
                    ctx.encoder,
                    run.blend,
                    crop.scissor,
                )?;
            }
        }
        Ok(())
    }

    /// Draws `run`, whose blend modes the ctx.device draws directly, in a pass of
    /// its own between the operations of its recorded run that isolate their
    /// coverage. In a partial frame its edges take their four samples over the
    /// rect the frame redraws alone.
    fn draw_native_run(
        &mut self,
        inputs: &PreparedSegment<'_>,
        run: &DrawRun,
        clip: &ClipChain,
        ctx: &mut ReplayContext<'_>,
        target: RenderTarget<'_>,
    ) -> Result<()> {
        const LABEL: &str = "Native run between coverage operations";
        const LOAD: wgpu::LoadOp<wgpu::Color> = wgpu::LoadOp::Load;

        let segment = inputs.segment;
        let edges = TessellatedEdges::from_present(segment.run_draws_tessellated_edges(run));
        let stroke_depth = StrokeDepth::from_present(segment.run_single_coverage_steps(run) > 0);
        let bounded = ctx
            .partial_rect
            .as_deref()
            .map(|partial| partial.rect)
            .filter(|_| edges == TessellatedEdges::Present);
        if let Some(rect) = bounded
            && let Some(rect_pass) = target.prepare_partial_four_sample(
                ctx.encoder,
                PassGpu {
                    device: ctx.device,
                    pipelines: ctx.pipelines,
                    resources: ctx.resources,
                },
                LABEL,
                rect,
                stroke_depth,
                LOAD,
            )?
        {
            let size = rect_pass.att_size();
            let origin = rect_pass.origin_in(self.attachment_origin);
            return self.over_attachment(origin, size, ctx, |replay, ctx| {
                let footprint = MaskFootprint::from_run(segment, run, size, origin);
                let covers = scissor_covers_clip(run);
                match replay.prepare_clip_binding(segment, clip, covers, footprint, ctx) {
                    Ok(binding) => replay.viewport_bind_group = binding,
                    Err(err) => {
                        rect_pass.abort(ctx.resources);
                        return Err(err);
                    }
                }
                let pass = rect_pass.open_pass(ctx.encoder, LABEL);
                replay.replay_native_run(
                    inputs,
                    run,
                    OpenPass {
                        pass,
                        size,
                        device: ctx.device,
                        pipelines: ctx.pipelines,
                    },
                );
                rect_pass.finish(
                    target
                        .texture
                        .expect("BUG: a rect-sized four-sample pass was prepared from a texture"),
                    ctx.encoder,
                    ctx.resources,
                );
                Ok(())
            });
        }
        let pass = if bounded.is_some() {
            target.begin_single_sample_pass_with_depth(
                ctx.encoder,
                ctx.resources,
                LABEL,
                LOAD,
                stroke_depth,
            )
        } else {
            target.begin_pass(
                ctx.encoder,
                PassGpu {
                    device: ctx.device,
                    pipelines: ctx.pipelines,
                    resources: ctx.resources,
                },
                LABEL,
                edges,
                stroke_depth,
                LOAD,
            )?
        };
        self.replay_native_run(
            inputs,
            run,
            OpenPass {
                pass,
                size: ctx.viewport_size,
                device: ctx.device,
                pipelines: ctx.pipelines,
            },
        );
        Ok(())
    }

    /// Draws `run` in `open`, which has just opened.
    fn replay_native_run(
        &self,
        inputs: &PreparedSegment<'_>,
        run: &DrawRun,
        mut open: OpenPass<'_, '_>,
    ) {
        let segment = inputs.segment;
        open.pass.set_viewport(open.size);
        open.pass.set_bind_group(0, &self.viewport_bind_group, &[]);
        match run {
            DrawRun::Tess(range) => {
                if let Some(tess) = inputs.tess {
                    self.replay_tessellated_geometry(segment, range.clone(), tess, &mut open);
                }
            }
            DrawRun::ResidentMesh(range) => {
                if let Some(resident) = inputs.resident_meshes {
                    self.replay_resident_meshes(segment, range.clone(), resident, &mut open);
                }
            }
            gradient => {
                let Some((kind, slot)) = gradient_arena(gradient) else {
                    return;
                };
                let Some(buffer) = &inputs.buffers[slot] else {
                    return;
                };
                ensure_gradients(
                    open.device,
                    segment,
                    gradient,
                    open.pipelines,
                    open.pass.samples(),
                    open.pass.stroke_depth(),
                );
                self.bind_unit_quad(&mut open.pass);
                open.pass.set_vertex_buffer(1, buffer.slice(..));
                self.replay_gradient_run(
                    inputs,
                    kind,
                    gradient,
                    &mut open,
                    &mut QuadReplayState::default(),
                );
            }
        }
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
        self.bind_unit_quad(pass);
        0..6
    }
}
