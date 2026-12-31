//! Destination-sensitive primitive replay with independent geometric coverage.
use flui_painting::paint::BlendMode;

use super::{
    GpuReplay, MeshBuffers,
    ordered::{PreparedSegment, gradient_arena},
    path_meshes::ResidentGeometry,
    scissor_texels,
};
use crate::{
    device::{
        RenderTarget,
        domain::PreparedCost,
        encoder::{CountedPass, FrameEncoder},
        samples::{DepthUse, PassDepth, Samples, SingleCoverage},
    },
    error::Result,
    pipelines::effects::GradientKind,
    pipelines::textures::texture_bind_group,
    pipelines::variants::{ShapeGeometry, needs_portable},
    pixel_space::{AttachmentOrigin, TexelRect},
    record::command_ir::{
        CachedImageDraw, DrawRun, DrawSegment, FillPass, GradientRun, RecordedRun, ScissorRect,
        TessEdges,
    },
    replay::pipeline_set::PipelineSet,
    replay::sample_pass::{TessellatedEdges, serves_four_samples},
    replay::{ReplayContext, portable_coverage::PreparedCoverage, quad},
    resources::GpuResources,
};

/// Whether `run` is drawn in passes of its own ([`GpuReplay::flush_coverage_run`]): a draw of it
/// keeps its coverage apart from its colour, or a fill of it asks for them.
pub(super) fn run_needs_portable(
    device: &wgpu::Device,
    segment: &DrawSegment,
    run: &RecordedRun,
) -> bool {
    match &run.kind {
        DrawRun::CachedImage(range) => {
            let is_cut = run.is_cut_smoothly();
            segment.cached_images[range.clone()].iter().any(|draw| {
                (is_cut || draw.instance.has_smooth_sides()) && needs_portable(device, draw.mode)
            })
        }
        DrawRun::Tess(range) => {
            run.is_cut_smoothly()
                && segment.tess_batches[range.clone()]
                    .iter()
                    .any(|batch| needs_portable(device, batch.pipeline_key.blend_mode()))
        }
        DrawRun::ResidentMesh(range) => {
            run.is_cut_smoothly()
                && segment.resident_mesh_batches[range.clone()]
                    .iter()
                    .any(|batch| needs_portable(device, batch.pipeline_key.blend_mode()))
        }
        // A fill is recorded as tiles only under a mode their coverage is exact under
        // (`PipelineKey::for_tiles`).
        DrawRun::PathTiles(_) => false,
        DrawRun::ShaderFill(_) => segment.fill_pass(&run.kind) == Some(FillPass::Own),
        // The shader smooths the edge of every other box, one with square corners too: neither corner
        // radii nor the clip chain rules out partial coverage, and `Paint::anti_alias` is not carried
        // by gradient instances.
        gradient => segment
            .gradient_spans(gradient)
            .any(|(_, span)| span.covers_in_part(run) && needs_portable(device, span.blend)),
    }
}

// Bounds come from the geometry sent to the vertex stage, scaled by the same
// requested viewport. Scissor is a conservative intersection, never coverage.
pub(super) struct CoverageCrop {
    pub(super) region: TexelRect,
    pub(super) scissor: TexelRect,
}

pub(super) fn crop(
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

/// The attachments a tessellated shape is isolated on, at the sample count that is served: four
/// for edges that need them, resolved into the scratch, or one onto the scratch itself.
struct IsolationAttachments {
    /// The four-sample colour and coverage; `None` for a pass at one sample.
    multisampled: Option<[wgpu::TextureView; 2]>,
    /// The depth of a stroke that covers a sample once, where the ledger has room for it.
    depth: Option<wgpu::TextureView>,
}

impl IsolationAttachments {
    /// What the pass over `region` draws on. Where the format or the memory ledger's hard limit
    /// refuses four samples, `edges` are drawn at one and the downgrade is counted (ADR-0454 §4).
    fn take(
        encoder: &mut FrameEncoder,
        (device, resources): (&wgpu::Device, &mut GpuResources),
        format: wgpu::TextureFormat,
        region: TexelRect,
        edges: TessellatedEdges,
        single_coverage: SingleCoverage,
    ) -> Self {
        const COVERAGE: wgpu::TextureFormat = wgpu::TextureFormat::R8Unorm;
        const DEPTH: wgpu::TextureFormat = wgpu::TextureFormat::Depth16Unorm;
        let (width, height) = (region.width(), region.height());
        let is_stepped = single_coverage == SingleCoverage::Required;
        if edges == TessellatedEdges::Present {
            let four = Samples::Four;
            let refused = if serves_four_samples(format, device.features()) {
                let taken = if is_stepped {
                    resources
                        .take_pass_attachments(width, height, [format, COVERAGE, DEPTH], four)
                        .map(|[source, coverage, depth]| ([source, coverage], Some(depth)))
                } else {
                    resources
                        .take_pass_attachments(width, height, [format, COVERAGE], four)
                        .map(|colors| (colors, None))
                };
                match taken {
                    Ok((colors, depth)) => {
                        return Self {
                            multisampled: Some(colors),
                            depth,
                        };
                    }
                    Err(refused) => Some((refused.requested, refused.limit)),
                }
            } else {
                None
            };
            encoder.count_sample_downgrade();
            tracing::debug!(
                ?format,
                width,
                height,
                bytes_requested_and_limit = ?refused,
                "an isolated shape draws its edges at one sample"
            );
        }
        let depth = is_stepped
            .then(|| resources.take_pass_attachments(width, height, [DEPTH], Samples::One));
        Self {
            multisampled: None,
            depth: match depth {
                Some(Ok([view])) => Some(view),
                Some(Err(refused)) => {
                    tracing::debug!(
                        requested = refused.requested,
                        limit = refused.limit,
                        "the memory ledger's hard limit refused an isolation stroke depth attachment"
                    );
                    None
                }
                None => None,
            },
        }
    }
}

/// Opens the pass that draws a shape into `scratch`, its colour and its coverage apart.
pub(super) fn isolation_pass<'a>(
    encoder: &'a mut FrameEncoder,
    (device, resources): (&wgpu::Device, &mut GpuResources),
    scratch: &'a PreparedCoverage<'a>,
    crop: &CoverageCrop,
    edges: TessellatedEdges,
    single_coverage: SingleCoverage,
) -> CountedPass<'a> {
    let views = [scratch.source_view(), scratch.coverage_view()];
    let attachments = IsolationAttachments::take(
        encoder,
        (device, resources),
        scratch.format(),
        crop.region,
        edges,
        single_coverage,
    );
    let color_attachments = [0, 1].map(|index| {
        let multisampled = attachments.multisampled.as_ref().map(|views| &views[index]);
        Some(wgpu::RenderPassColorAttachment {
            view: multisampled.unwrap_or(views[index]),
            resolve_target: multisampled.map(|_| views[index]),
            depth_slice: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                store: if multisampled.is_some() {
                    wgpu::StoreOp::Discard
                } else {
                    wgpu::StoreOp::Store
                },
            },
        })
    });
    let descriptor = wgpu::RenderPassDescriptor {
        label: None,
        color_attachments: &color_attachments,
        depth_stencil_attachment: attachments.depth.as_ref().map(|view| {
            wgpu::RenderPassDepthStencilAttachment {
                view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(0.0),
                    store: wgpu::StoreOp::Discard,
                }),
                stencil_ops: None,
            }
        }),
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    };
    let label = "Isolate paint and geometric coverage";
    let depth_use = DepthUse::from_present(attachments.depth.is_some());
    let mut pass = if attachments.multisampled.is_some() {
        // Each caller draws in the pass, so it never resolves without a draw.
        encoder.begin_multisample_pass(label, &descriptor, None, depth_use)
    } else if depth_use == DepthUse::Strokes {
        encoder.begin_stroke_depth_pass(label, &descriptor)
    } else {
        encoder.begin_render_pass(label, &descriptor)
    };
    pass.step_single_coverage(
        PassDepth::single_coverage(pass.depth_use()),
        (crop.region.width(), crop.region.height()),
    );
    pass.set_scissor(crop.scissor.addressed_from(crop.region));
    pass
}

/// The binding that maps `crop` onto the attachment of a tessellated shape's scratch.
fn shape_mapping(crop: &CoverageCrop, ctx: &mut ReplayContext<'_>) -> wgpu::BindGroup {
    mapping_binding(
        ctx.device,
        ctx.pipelines.shape_isolation_bind_group_layout(),
        crop.region,
        ctx.viewport_size,
        ctx.resources,
    )
}

/// Draws one shape, which fits `crop`, into a scratch of its own, colour and coverage apart, and
/// blends it over `target` under `mode`. `draw` records it in the scratch's pass.
fn draw_apart(
    ctx: &mut ReplayContext<'_>,
    target: RenderTarget<'_>,
    crop: &CoverageCrop,
    mode: BlendMode,
    edges: TessellatedEdges,
    single_coverage: SingleCoverage,
    draw: impl FnOnce(&wgpu::Device, &mut PipelineSet, &mut CountedPass<'_>),
) -> Result<()> {
    let scratch =
        PreparedCoverage::prepare(ctx.device, ctx.resources, target, crop.region, ctx.encoder)?;
    {
        let mut pass = isolation_pass(
            ctx.encoder,
            (ctx.device, ctx.resources),
            &scratch,
            crop,
            edges,
            single_coverage,
        );
        draw(ctx.device, ctx.pipelines, &mut pass);
    }
    scratch.composite(
        ctx.pipelines.portable_coverage(ctx.device),
        ctx.device,
        ctx.resources,
        ctx.encoder,
        mode,
        crop.scissor,
    )
}

impl GpuReplay {
    /// Draws `segment.runs[index]`, whose draws keep their coverage apart from their colour, each
    /// into a scratch of its own. A run holds no draw beside them that asks for none
    /// (`DrawSegment::record_run`).
    pub(super) fn flush_coverage_run(
        &mut self,
        inputs: &PreparedSegment<'_>,
        index: usize,
        ctx: &mut ReplayContext<'_>,
        target: RenderTarget<'_>,
    ) -> Result<()> {
        let segment = inputs.segment;
        let recorded = &segment.runs[index];
        match &recorded.kind {
            DrawRun::CachedImage(range) => {
                for draw in &segment.cached_images[range.clone()] {
                    self.draw_image_apart(draw, ctx, target)?;
                }
                Ok(())
            }
            DrawRun::ShaderFill(range) => {
                self.flush_fills_apart(inputs, range.clone(), recorded, ctx, target)
            }
            DrawRun::Tess(range) => {
                for index in range.clone() {
                    self.draw_tess_apart(inputs, index, ctx, target)?;
                }
                Ok(())
            }
            DrawRun::ResidentMesh(range) => {
                for index in range.clone() {
                    self.draw_resident_mesh_apart(inputs, index, ctx, target)?;
                }
                Ok(())
            }
            run => self.draw_gradients_apart(inputs, run, ctx, target),
        }
    }

    /// The texels of the attachment a draw over `points`, cut by `scissor`, may write.
    fn crop_around(
        &self,
        points: impl Iterator<Item = [f32; 2]>,
        scissor: ScissorRect,
        ctx: &ReplayContext<'_>,
    ) -> Option<CoverageCrop> {
        crop(
            points,
            self.uniform_size,
            ctx.viewport_size,
            scissor,
            self.attachment_origin,
        )
    }

    fn draw_image_apart(
        &self,
        draw: &CachedImageDraw,
        ctx: &mut ReplayContext<'_>,
        target: RenderTarget<'_>,
    ) -> Result<()> {
        let CachedImageDraw {
            key,
            generation,
            route,
            instance,
            scissor,
            mode,
            filter,
        } = draw;
        let Some(crop) = self.crop_around(instance.corners().into_iter(), *scissor, ctx) else {
            return Ok(());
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
            return Ok(());
        };
        ctx.resources.reserve_prepared(PreparedCost::objects(2))?;
        let buffer = ctx
            .resources
            .buffer_pool_mut()
            .acquire_vertex_buffer_with_belt(
                ctx.device,
                ctx.encoder.untallied(),
                "Isolated image quad",
                bytemuck::bytes_of(instance),
            )
            .clone();
        ctx.resources.count_bind_group_creation();
        let texture_binding = texture_bind_group(
            ctx.device,
            &ctx.pipelines.texture_bind_group_layout,
            "Isolated image source",
            (&self.linear_sampler, &texture),
            range
                .as_ref()
                .unwrap_or_else(|| ctx.resources.texture_cache().sdr_range()),
        );
        let filter_binding = filter
            .map(|filter| {
                filter.upload(
                    ctx.device,
                    &ctx.pipelines.image_filter_layout,
                    ctx.resources,
                )
            })
            .transpose()?;
        let filtered = filter_binding.is_some();
        let (mapping_layout, _) = ctx.pipelines.image_isolation(ctx.device, *route, filtered);
        let mapping = mapping_binding(
            ctx.device,
            mapping_layout,
            crop.region,
            ctx.viewport_size,
            ctx.resources,
        );
        draw_apart(
            ctx,
            target,
            &crop,
            *mode,
            TessellatedEdges::Absent,
            SingleCoverage::NotNeeded,
            |device, pipelines, pass| {
                let (_, pipeline) = pipelines.image_isolation(device, *route, filtered);
                pass.set_pipeline(pipeline);
                pass.set_bind_group(0, &self.viewport_bind_group, &[]);
                pass.set_bind_group(1, &texture_binding, &[]);
                pass.set_bind_group(2, &mapping, &[]);
                if let Some(binding) = &filter_binding {
                    binding.bind(3, pass);
                }
                self.quads.bind(pass);
                pass.set_vertex_buffer(1, buffer.slice(..));
                pass.draw_indexed(quad::QUAD, 0, 0..1);
            },
        )
    }

    /// Draws tessellated batch `index` of the segment.
    fn draw_tess_apart(
        &self,
        inputs: &PreparedSegment<'_>,
        index: usize,
        ctx: &mut ReplayContext<'_>,
        target: RenderTarget<'_>,
    ) -> Result<()> {
        let Some(tess) = inputs.tess else {
            return Ok(());
        };
        let segment = inputs.segment;
        let batch = &segment.tess_batches[index];
        let indices = batch.index_start..batch.index_start + batch.index_count;
        let points = segment.indices[indices.start as usize..indices.end as usize]
            .iter()
            .map(|index| segment.vertices[*index as usize].position);
        let Some(crop) = self.crop_around(points, batch.scissor, ctx) else {
            return Ok(());
        };
        let mapping = shape_mapping(&crop, ctx);
        draw_apart(
            ctx,
            target,
            &crop,
            batch.pipeline_key.blend_mode(),
            TessellatedEdges::from_present(batch.edges == TessEdges::Free),
            batch.single_coverage,
            |device, pipelines, pass| {
                let (samples, depth) = (pass.samples(), pass.depth_use());
                pass.set_pipeline(pipelines.shape_isolation(
                    device,
                    ShapeGeometry::Baked,
                    samples,
                    depth,
                ));
                pass.set_bind_group(0, &self.viewport_bind_group, &[]);
                tess.clips.bind(index, pass);
                pass.set_bind_group(2, &mapping, &[]);
                pass.set_vertex_buffer(0, tess.vertex_buffer.slice(..));
                pass.set_index_buffer(tess.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(indices, 0, 0..1);
            },
        )
    }

    /// Draws batch `index` of the segment's meshes the path cache keeps on the GPU.
    fn draw_resident_mesh_apart(
        &self,
        inputs: &PreparedSegment<'_>,
        index: usize,
        ctx: &mut ReplayContext<'_>,
        target: RenderTarget<'_>,
    ) -> Result<()> {
        let segment = inputs.segment;
        let batch = &segment.resident_mesh_batches[index];
        let Some(resident) = inputs.resident_meshes else {
            return Ok(());
        };
        let Some(positions) = resident.positions(batch) else {
            return Ok(());
        };
        let points = segment
            .mesh_instances(batch)
            .iter()
            .flat_map(|draw| positions.iter().map(|&position| draw.place(position)));
        let Some(crop) = self.crop_around(points, batch.scissor, ctx) else {
            return Ok(());
        };
        let Some(geometry) = resident.geometry(index, batch) else {
            return Ok(());
        };
        let mapping = shape_mapping(&crop, ctx);
        draw_apart(
            ctx,
            target,
            &crop,
            batch.pipeline_key.blend_mode(),
            TessellatedEdges::Present,
            batch.single_coverage,
            |device, pipelines, pass| {
                let drawn = match geometry {
                    ResidentGeometry::Mesh { .. } => ShapeGeometry::Resident,
                    ResidentGeometry::Baked { .. } => ShapeGeometry::Baked,
                };
                let (samples, depth) = (pass.samples(), pass.depth_use());
                pass.set_pipeline(pipelines.shape_isolation(device, drawn, samples, depth));
                pass.set_bind_group(0, &self.viewport_bind_group, &[]);
                resident.clips.bind(index, pass);
                pass.set_bind_group(2, &mapping, &[]);
                match geometry {
                    ResidentGeometry::Mesh { mesh, instances } => {
                        pass.set_vertex_buffer(0, mesh.positions.slice(..));
                        pass.set_vertex_buffer(1, instances.slice(..));
                        pass.set_index_buffer(mesh.indices.slice(..), wgpu::IndexFormat::Uint32);
                        pass.draw_indexed(mesh.drawn, 0, batch.instances());
                    }
                    ResidentGeometry::Baked {
                        vertex_buffer,
                        index_buffer,
                        indices,
                    } => {
                        pass.set_vertex_buffer(0, vertex_buffer.slice(..));
                        pass.set_index_buffer(index_buffer.slice(..), wgpu::IndexFormat::Uint32);
                        pass.draw_indexed(indices, 0, 0..1);
                    }
                }
            },
        )
    }

    /// Draws the gradients of `run`, each instance apart: a shared mode does not make operations
    /// that overlap one operator.
    fn draw_gradients_apart(
        &self,
        inputs: &PreparedSegment<'_>,
        run: &DrawRun,
        ctx: &mut ReplayContext<'_>,
        target: RenderTarget<'_>,
    ) -> Result<()> {
        let segment = inputs.segment;
        let Some((kind, slot)) = gradient_arena(run) else {
            return Ok(());
        };
        let (Some(buffer), Some(stops)) = (&inputs.buffers[slot], inputs.stop_binding) else {
            return Ok(());
        };
        for (piece, run) in segment.gradient_spans(run) {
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
                let Some(crop) = self.crop_around(corners.into_iter(), run.scissor, ctx) else {
                    continue;
                };
                let mapping = mapping_binding(
                    ctx.device,
                    ctx.pipelines.gradient_isolation_bind_group_layout(),
                    crop.region,
                    ctx.viewport_size,
                    ctx.resources,
                );
                draw_apart(
                    ctx,
                    target,
                    &crop,
                    run.blend,
                    TessellatedEdges::from_present(run.mesh().is_some()),
                    run.single_coverage,
                    |device, pipelines, pass| {
                        let (samples, depth) = (pass.samples(), pass.depth_use());
                        pass.set_pipeline(
                            pipelines.gradient_isolation(device, kind, samples, depth),
                        );
                        pass.set_bind_group(0, &self.viewport_bind_group, &[]);
                        pass.set_bind_group(1, stops, &[]);
                        pass.set_bind_group(2, &mapping, &[]);
                        pass.set_vertex_buffer(1, buffer.slice(..));
                        let indices = self.bind_gradient_geometry(pass, run, inputs.gradient_mesh);
                        pass.draw_indexed(indices, 0, index as u32..index as u32 + 1);
                    },
                )?;
            }
        }
        Ok(())
    }

    /// Binds the geometry the instances of `run` are drawn over in a fresh pass,
    /// its mesh or a box, and returns the range of indices to draw.
    fn bind_gradient_geometry(
        &self,
        pass: &mut CountedPass<'_>,
        run: &GradientRun,
        mesh: Option<&MeshBuffers>,
    ) -> std::ops::Range<u32> {
        if let Some(range) = run.mesh() {
            mesh.expect("BUG: a segment with a mesh run uploads its gradient mesh")
                .bind(pass);
            return range.clone();
        }
        self.quads.bind(pass);
        self.quads.of_gradient(&run.form)
    }
}
