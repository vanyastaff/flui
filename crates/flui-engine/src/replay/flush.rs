//! `GpuReplay` segment-flush machinery: the ordered `flush_segment` and its helpers.
//!
//! Holds ordered `flush_segment` and every typed-arena replay helper it
//! drives (instanced batches, gradients, tessellated geometry, cached and
//! external images, and the texture-batch blend variants). The dispatch core
//! (`new` / `submit` / `replay_items`) stays in the parent
//! `replay` module.
//!
//! These are inherent `impl GpuReplay` methods on a descendant module of
//! `replay`, so they retain access to `GpuReplay`'s private fields.

use std::sync::Arc;

use super::GpuReplay;
use crate::{
    pipelines::effects::GradientKind,
    pipelines::textures::texture_bind_group,
    pixel_space::{AttachmentOrigin, TexelRect},
    record::command_ir::{DrawRun, DrawSegment, ScissorRect},
    replay::{
        pipeline_set::PipelineSet,
        sample_pass::{PassGpu, RenderTargetPass as _, TessellatedEdges},
    },
    resources::{
        GpuResources,
        generation::{Generation, PageGeneration},
        image_range::ImageRangeBinding,
        uniform_pool::{DynamicUniformBinding, RingBlock},
    },
    shaders::keys::PipelineKey,
};

/// Target, sampling, blend mode, and scissor for a texture-batch flush.
#[derive(Clone, Copy)]
pub(crate) struct TextureBatchDraw<'a> {
    pub mode: flui_painting::paint::BlendMode,
    pub target: crate::device::RenderTarget<'a>,
    pub texture_view: &'a wgpu::TextureView,
    /// The range of the image `texture_view` holds; `None` for a texture that
    /// is not an image with a range, which binds the cache's SDR range.
    pub range: Option<&'a ImageRangeBinding>,
    pub sampling: BatchSampling,
    pub scissor: ScissorRect,
}

/// The sampler a batch of textured quads binds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BatchSampling {
    /// The nearest texel.
    Nearest,
    /// Bilinear and trilinear without anisotropy: a composited layer.
    Linear,
    /// A decoded image's trilinear sampler, with anisotropy
    /// ([`crate::pipelines::samplers::TRILINEAR_IMAGE`]).
    Image,
}

impl BatchSampling {
    /// The sampling of a composite whose foreground is read by `filter`.
    pub(crate) const fn composite(filter: wgpu::FilterMode) -> Self {
        match filter {
            wgpu::FilterMode::Nearest => Self::Nearest,
            wgpu::FilterMode::Linear => Self::Linear,
        }
    }
}

struct PreparedTess {
    vertex_buffer: wgpu::Buffer,
    index_buffer: wgpu::Buffer,
    clip_bindings: smallvec::SmallVec<[DynamicUniformBinding; 2]>,
    batch_clip_slots: smallvec::SmallVec<[u32; 8]>,
}

/// CPU-baked fallback buffers for any [`ResidentMeshBatch`](crate::record::command_ir::ResidentMeshBatch) whose GPU buffers
/// were absent at flush (hard-limit refusal or dropped GPU half, ADR-0466).
struct PreparedResidentFallback {
    vertex_buffer: wgpu::Buffer,
    index_buffer: wgpu::Buffer,
    /// `(index_start, index_count)` per `segment.resident_mesh_batches` entry;
    /// `None` for batches that draw via their GPU-resident mesh.
    ranges: Vec<Option<(u32, u32)>>,
}

pub(super) struct PreparedResidentMeshes {
    /// Pooled vertex buffer holding `segment.resident_mesh_instances` (40 bytes
    /// each); `None` when every batch in the segment took the baked fallback.
    instance_buffer: Option<wgpu::Buffer>,
    clip_bindings: smallvec::SmallVec<[DynamicUniformBinding; 2]>,
    batch_clip_slots: smallvec::SmallVec<[u32; 8]>,
    fallback: Option<PreparedResidentFallback>,
}

/// What an image's texture binds through: the bind group of the atlas page of
/// that generation, or one of its own.
#[derive(Clone)]
enum CachedImageBinding {
    Atlas(PageGeneration),
    Standalone(wgpu::BindGroup),
}

/// The `wgpu::BindGroup`s [`super::GpuReplay`] keeps for decoded images, each
/// under the generation of the texture it binds (ADR-0461 §3): a binding is
/// taken only for the placement it was made for, and
/// [`Self::retain_placed`] drops the ones whose texture the cache evicted, so
/// none keeps an evicted texture alive.
pub(crate) struct ImageBindGroupCache {
    /// The shared bind group of each atlas page, by the page's generation.
    atlas_pages: rustc_hash::FxHashMap<PageGeneration, wgpu::BindGroup>,
    /// Each image's binding and the generation of the entry it was made for.
    entries: rustc_hash::FxHashMap<
        crate::resources::texture_cache::TextureKey,
        (Generation, CachedImageBinding),
    >,
}

impl ImageBindGroupCache {
    pub(crate) fn new() -> Self {
        Self {
            atlas_pages: rustc_hash::FxHashMap::default(),
            entries: rustc_hash::FxHashMap::default(),
        }
    }

    /// Drops every binding whose texture `cache` no longer holds at the
    /// generation it was made for, and every page binding of a page it
    /// dropped.
    pub(crate) fn retain_placed(&mut self, cache: &crate::resources::texture_cache::TextureCache) {
        self.entries
            .retain(|key, (generation, _)| cache.is_placed(key, *generation));
        self.atlas_pages.retain(|page, _| cache.holds_page(*page));
    }

    pub(crate) fn reclaim(&mut self) {
        self.entries.clear();
        self.entries.shrink_to_fit();
        self.atlas_pages.clear();
        self.atlas_pages.shrink_to_fit();
    }

    /// The binding of `key`'s texture at `generation`; `None` when none was
    /// made for that placement.
    fn binding(
        &self,
        key: &crate::resources::texture_cache::TextureKey,
        generation: Generation,
    ) -> Option<&CachedImageBinding> {
        self.entries
            .get(key)
            .filter(|(made_for, _)| *made_for == generation)
            .map(|(_, binding)| binding)
    }

    /// Binds `source`, a sampler and the texture's view, under `key` at
    /// `generation` with its image's `range`, replacing a binding made for
    /// another placement: an atlas entry shares the bind group of its page,
    /// named by the page's generation, and no image with a range other than
    /// SDR is packed, so a page binds the `range` of its first entry, an SDR
    /// one.
    fn ensure_entry(
        &mut self,
        (key, generation): (&crate::resources::texture_cache::TextureKey, Generation),
        atlas_page: Option<PageGeneration>,
        source: (&wgpu::Sampler, &wgpu::TextureView),
        range: &ImageRangeBinding,
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
    ) -> bool {
        if self.binding(key, generation).is_some() {
            return false;
        }
        let mut created = false;
        let binding = if let Some(page) = atlas_page {
            self.atlas_pages.entry(page).or_insert_with(|| {
                created = true;
                texture_bind_group(
                    device,
                    layout,
                    "Shared Atlas Texture Bind Group",
                    source,
                    range,
                )
            });
            CachedImageBinding::Atlas(page)
        } else {
            created = true;
            CachedImageBinding::Standalone(texture_bind_group(
                device,
                layout,
                "Cached Texture Bind Group",
                source,
                range,
            ))
        };
        self.entries.insert(key.clone(), (generation, binding));
        created
    }

    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn entry_count(&self) -> usize {
        self.entries.len()
    }

    /// How many atlas pages have a shared bind group.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn atlas_page_count(&self) -> usize {
        self.atlas_pages.len()
    }
}

pub(super) struct PreparedCachedImages {
    pub(super) instance_buffer: wgpu::Buffer,
}

/// A segment's gradient mesh arena, uploaded once per flush. A mesh run
/// (`GradientRun::mesh`) binds it in place of the unit quad; its vertices
/// share the quad's layout, so the gradient pipelines draw either.
struct GradientMesh {
    vertex_buffer: wgpu::Buffer,
    index_buffer: wgpu::Buffer,
}

impl GradientMesh {
    fn prepare(
        segment: &DrawSegment,
        device: &wgpu::Device,
        encoder: &mut crate::device::encoder::FrameEncoder,
        resources: &mut GpuResources,
    ) -> Option<Self> {
        if segment.gradient_mesh_indices.is_empty() {
            return None;
        }
        let (vertex_buffer, index_buffer) = resources
            .buffer_pool_mut()
            .acquire_vertex_and_index_buffers_with_belt(
                device,
                encoder.untallied(),
                "Gradient Mesh Vertex Buffer",
                bytemuck::cast_slice(&segment.gradient_mesh_vertices),
                "Gradient Mesh Index Buffer",
                bytemuck::cast_slice(&segment.gradient_mesh_indices),
            );
        Some(Self {
            vertex_buffer: vertex_buffer.clone(),
            index_buffer: index_buffer.clone(),
        })
    }

    fn bind(&self, pass: &mut crate::device::encoder::CountedPass<'_>) {
        pass.set_vertex_buffer(0, self.vertex_buffer.slice(..));
        pass.set_index_buffer(self.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
    }
}

// =============================================================================
// Scissor clamping
// =============================================================================
//
// A recorded scissor stays signed, in root device pixels (`RootRect`). Only
// `scissor_texels` turns one into texels of the attachment a pass draws into,
// and a pass takes a scissor as a `TexelRect` alone. A scissor with no texel
// in the attachment skips its draw.

/// The texels of `scissor` in an attachment of `size` at `origin`: the whole
/// attachment when no clip is active, `None` when the draw has no texel to
/// write and the caller skips it.
pub(super) fn scissor_texels(
    scissor: ScissorRect,
    size: (u32, u32),
    origin: AttachmentOrigin,
) -> Option<TexelRect> {
    match scissor {
        Some(rect) => rect.in_attachment(origin, size),
        None => TexelRect::whole(size),
    }
}

/// Sets `render_pass`'s scissor for one draw region and reports whether the
/// caller issues its draw: `false` when the region has no texel in the
/// attachment.
///
/// Texture and tessellation replay call this; ordered quad replay keeps the
/// same rect across the draws of its render pass.
pub(super) fn set_clamped_scissor(
    render_pass: &mut crate::device::encoder::CountedPass<'_>,
    scissor: ScissorRect,
    size: (u32, u32),
    origin: AttachmentOrigin,
) -> bool {
    let Some(rect) = scissor_texels(scissor, size, origin) else {
        return false;
    };
    render_pass.set_scissor(rect);
    true
}

// GPU rendering routinely converts between numeric types for pixel coordinates,
// color channels, buffer indices, and instance counts; flush methods also carry
// many GPU-handle parameters.
#[expect(
    clippy::too_many_arguments,
    reason = "the flush methods take device, queue, pipelines, resources and encoder as independent borrows of the frame's GPU state that the caller holds as separate locals"
)]
impl GpuReplay {
    // =========================================================================
    // Segment-flush entry point
    // =========================================================================

    fn prepare_tessellated_geometry(
        &mut self,
        segment: &DrawSegment,
        device: &Arc<wgpu::Device>,
        encoder: &mut crate::device::encoder::FrameEncoder,
        pipelines: &mut PipelineSet,
        resources: &mut GpuResources,
    ) -> crate::error::Result<Option<PreparedTess>> {
        use crate::record::command_ir::ClipUniform;
        const CLIP_BYTES: usize = std::mem::size_of::<ClipUniform>();
        const CLIP_INDEX_THRESHOLD: usize = 8;

        if segment.vertices.is_empty() || segment.tess_batches.is_empty() {
            return Ok(None);
        }

        let mut batch_clip_slots: smallvec::SmallVec<[u32; 8]> = smallvec::SmallVec::new();
        batch_clip_slots
            .try_reserve_exact(segment.tess_batches.len())
            .map_err(|_| crate::error::Error::PreparedResourceLimit {
                resource: "tessellated clip slots",
                requested: segment.tess_batches.len(),
                limit: usize::MAX,
            })?;

        let unclipped_bytes: [u8; CLIP_BYTES] = bytemuck::cast(ClipUniform::from_resolved(
            crate::record::state_stack::ResolvedClip::NONE,
        ));
        let mut unique_uniforms: smallvec::SmallVec<[[u8; CLIP_BYTES]; 2]> =
            smallvec::SmallVec::new();
        #[expect(
            clippy::disallowed_types,
            reason = "ClipUniform bytes carry application-authored clip bounds, radii and transforms, so large segments hash with a per-process random SipHash seed"
        )]
        let mut uniform_slots: Option<std::collections::HashMap<[u8; CLIP_BYTES], u32>> = None;
        for batch in &segment.tess_batches {
            let uniform = ClipUniform::from_resolved(batch.clip).for_key(batch.pipeline_key);
            let bytes: [u8; CLIP_BYTES] = bytemuck::cast(uniform);
            let found = if let Some(map) = &uniform_slots {
                map.get(&bytes).copied()
            } else {
                unique_uniforms
                    .iter()
                    .position(|u| u == &bytes)
                    .and_then(|idx| u32::try_from(idx).ok())
            };
            let slot = if let Some(existing) = found {
                existing
            } else {
                let idx = u32::try_from(unique_uniforms.len()).map_err(|_| {
                    crate::error::Error::PreparedResourceLimit {
                        resource: "tessellated unique clip count",
                        requested: unique_uniforms.len().saturating_add(1),
                        limit: u32::MAX as usize,
                    }
                })?;
                let reused_identity =
                    bytes == unclipped_bytes && self.identity_tess_clip_bind_group.is_some();
                if !reused_identity {
                    resources.reserve_prepared(crate::device::domain::PreparedCost::objects(2))?;
                }
                unique_uniforms.push(bytes);
                if let Some(map) = &mut uniform_slots {
                    map.insert(bytes, idx);
                } else if unique_uniforms.len() > CLIP_INDEX_THRESHOLD {
                    #[expect(
                        clippy::disallowed_types,
                        reason = "SipHash random seed guards application-authored clip uniforms past linear scan threshold"
                    )]
                    let mut map =
                        std::collections::HashMap::with_capacity(unique_uniforms.len() * 2);
                    for (i, u) in unique_uniforms.iter().enumerate() {
                        map.insert(*u, i as u32);
                    }
                    uniform_slots = Some(map);
                }
                idx
            };
            batch_clip_slots.push(slot);
        }
        // Build each distinct clip binding BEFORE the vertex/index buffers:
        // `alloc_block` needs the resources borrow and every tessellated batch
        // lands in one submit, so distinct clips keep distinct ring offsets while
        // batches sharing a clip reuse one uniform slice and one persistent bind group.
        let mut clip_bindings: smallvec::SmallVec<[DynamicUniformBinding; 2]> =
            smallvec::SmallVec::new();
        clip_bindings
            .try_reserve_exact(unique_uniforms.len())
            .map_err(|_| crate::error::Error::PreparedResourceLimit {
                resource: "tessellated clip bind groups",
                requested: unique_uniforms.len(),
                limit: usize::MAX,
            })?;
        for uniform_bytes in &unique_uniforms {
            if uniform_bytes == &unclipped_bytes {
                let bg = self
                    .identity_tess_clip_bind_group
                    .get_or_insert_with(|| {
                        use wgpu::util::DeviceExt as _;
                        let buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                            label: Some("Identity Tessellated Clip Uniform"),
                            contents: &unclipped_bytes,
                            usage: wgpu::BufferUsages::UNIFORM,
                        });
                        encoder.count_bind_group_creations(1);
                        device.create_bind_group(&wgpu::BindGroupDescriptor {
                            label: Some("Identity Tessellated Clip Bind Group"),
                            layout: pipelines.shape_cache_mut().clip_bind_group_layout(),
                            entries: &[wgpu::BindGroupEntry {
                                binding: 0,
                                resource: buf.as_entire_binding(),
                            }],
                        })
                    })
                    .clone();
                clip_bindings.push(DynamicUniformBinding::identity(bg));
            } else {
                let binding = resources.uniform_pool_mut().alloc_block(
                    RingBlock::TessellatedClip,
                    uniform_bytes,
                    pipelines.shape_cache_mut().clip_bind_group_layout(),
                );
                clip_bindings.push(binding);
            }
        }

        let (vertex_buffer, index_buffer) = resources
            .buffer_pool_mut()
            .acquire_vertex_and_index_buffers_with_belt(
                device,
                encoder.untallied(),
                "Shape Vertex Buffer",
                bytemuck::cast_slice(&segment.vertices),
                "Shape Index Buffer",
                bytemuck::cast_slice(&segment.indices),
            );

        Ok(Some(PreparedTess {
            vertex_buffer: vertex_buffer.clone(),
            index_buffer: index_buffer.clone(),
            clip_bindings,
            batch_clip_slots,
        }))
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "device, pipelines, resources and encoder are independent borrows of the frame's GPU state that the caller holds as separate locals"
    )]
    fn flush_tessellated_geometry(
        &mut self,
        segment: &DrawSegment,
        range: std::ops::Range<usize>,
        clip: Option<&crate::record::clip_chain::ClipChain>,
        prepared: Option<&PreparedTess>,
        viewport_size: (u32, u32),
        device: &Arc<wgpu::Device>,
        pipelines: &mut PipelineSet,
        resources: &mut GpuResources,
        encoder: &mut crate::device::encoder::FrameEncoder,
        target: crate::device::RenderTarget<'_>,
        load: wgpu::LoadOp<wgpu::Color>,
        partial_rect: Option<flui_layer::DamageRect>,
    ) -> crate::error::Result<()> {
        let Some(prepared) = prepared else {
            return Ok(());
        };
        let edges = TessellatedEdges::from_present(
            segment.run_draws_tessellated_edges(&DrawRun::Tess(range.clone())),
        );
        let stroke_depth = crate::device::samples::StrokeDepth::from_present(
            segment.tess_batches[range.clone()]
                .iter()
                .any(|b| b.single_coverage == crate::device::samples::SingleCoverage::Required),
        );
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
                "Shape Render Pass",
                rect,
                stroke_depth,
                load,
            )? {
                let pass_vp = partial_four.att_size();
                let rect_origin = partial_four.origin_in(self.attachment_origin);
                let prev_origin = std::mem::replace(&mut self.attachment_origin, rect_origin);
                let prev_uniform_size = std::mem::replace(&mut self.uniform_size, pass_vp);
                let bg_res = if let Some(clip) = clip {
                    let footprint = crate::replay::clip::MaskFootprint::from_run(
                        segment,
                        &DrawRun::Tess(range.clone()),
                        pass_vp,
                        self.attachment_origin,
                    );
                    self.prepare_clip_binding(
                        segment, clip, false, footprint, pass_vp, device, pipelines, resources,
                        encoder,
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
                    let mut render_pass = partial_four.open_pass(encoder, "Shape Render Pass");
                    render_pass.set_bind_group(0, &rect_bg, &[]);
                    let mut stroke_step = 0_u16;
                    self.replay_tessellated_geometry(
                        segment,
                        range,
                        prepared,
                        pass_vp,
                        device,
                        pipelines,
                        &mut render_pass,
                        &mut stroke_step,
                    );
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
                return Ok(());
            }
            let mut render_pass = target.begin_single_sample_pass_with_depth(
                encoder,
                resources,
                "Shape Render Pass",
                load,
                stroke_depth,
            );
            render_pass.set_bind_group(0, &self.viewport_bind_group, &[]);
            let mut stroke_step = 0_u16;
            self.replay_tessellated_geometry(
                segment,
                range,
                prepared,
                viewport_size,
                device,
                pipelines,
                &mut render_pass,
                &mut stroke_step,
            );
            return Ok(());
        }
        let mut render_pass = target.begin_pass(
            encoder,
            PassGpu {
                device,
                pipelines,
                resources,
            },
            "Shape Render Pass",
            edges,
            stroke_depth,
            load,
        )?;

        render_pass.set_bind_group(0, &self.viewport_bind_group, &[]);
        let mut stroke_step = 0_u16;
        self.replay_tessellated_geometry(
            segment,
            range,
            prepared,
            viewport_size,
            device,
            pipelines,
            &mut render_pass,
            &mut stroke_step,
        );
        Ok(())
    }

    fn replay_tessellated_geometry(
        &self,
        segment: &DrawSegment,
        range: std::ops::Range<usize>,
        prepared: &PreparedTess,
        viewport_size: (u32, u32),
        device: &Arc<wgpu::Device>,
        pipelines: &mut PipelineSet,
        render_pass: &mut crate::device::encoder::CountedPass<'_>,
        stroke_step: &mut u16,
    ) {
        use crate::device::samples::{PassDepth, SingleCoverage};

        render_pass.set_vertex_buffer(0, prepared.vertex_buffer.slice(..));
        render_pass.set_index_buffer(prepared.index_buffer.slice(..), wgpu::IndexFormat::Uint32);

        let (full_w, full_h) = viewport_size;
        let pass_depth = render_pass.stroke_depth();

        // Pin the viewport to (full_w, full_h) so that NDC [-1,+1] always maps to
        // exactly the requested viewport extent, regardless of the wgpu attachment
        // size.  Without this explicit set, wgpu's default viewport equals the
        // attachment dimensions — which diverges from full_w/full_h when rendering
        // into a pooled texture whose bucket is larger than the viewport.
        // Setting it explicitly is a no-op for the normal case where attachment ==
        // viewport, but is load-bearing for an oversized bucket.
        render_pass.set_viewport(0.0, 0.0, full_w as f32, full_h as f32, 0.0, 1.0);

        let mut active_key: Option<(PipelineKey, PassDepth)> = None;
        let mut active_clip_slot: Option<u32> = None;
        let mut custom_depth_vp = false;
        for (batch, &clip_slot) in segment.tess_batches[range.clone()]
            .iter()
            .zip(&prepared.batch_clip_slots[range])
        {
            let depth = PassDepth::for_draw(pass_depth, batch.single_coverage);
            if active_key != Some((batch.pipeline_key, depth)) {
                // `pipelines` and `device` are disjoint from the encoder/render_pass
                // borrows — no borrow conflict.
                let pipeline = pipelines.shape_pipeline(
                    device,
                    batch.pipeline_key,
                    render_pass.samples(),
                    depth,
                );
                render_pass.set_pipeline(pipeline);
                active_key = Some((batch.pipeline_key, depth));
            }

            if !set_clamped_scissor(
                render_pass,
                batch.scissor,
                (full_w, full_h),
                self.attachment_origin,
            ) {
                // The batch's scissor has no texel in this attachment.
                continue;
            }

            if active_clip_slot != Some(clip_slot) {
                prepared.clip_bindings[clip_slot as usize].bind(1, render_pass);
                active_clip_slot = Some(clip_slot);
            }

            if depth == PassDepth::SingleCoverage {
                *stroke_step = stroke_step
                    .checked_add(1)
                    .expect("BUG: pass_end caps single-coverage steps at u16::MAX");
                let z = SingleCoverage::depth_for_step(*stroke_step);
                render_pass.set_viewport(0.0, 0.0, full_w as f32, full_h as f32, z, z);
                custom_depth_vp = true;
            } else if custom_depth_vp {
                render_pass.set_viewport(0.0, 0.0, full_w as f32, full_h as f32, 0.0, 1.0);
                custom_depth_vp = false;
            }

            let start = batch.index_start;
            let end = start + batch.index_count;
            render_pass.draw_indexed(start..end, 0, 0..1);
        }
        if custom_depth_vp {
            render_pass.set_viewport(0.0, 0.0, full_w as f32, full_h as f32, 0.0, 1.0);
        }
    }

    /// Prepares clip bind groups, the 40-byte instance buffer, and (only when
    /// a batch's GPU buffers are absent) baked fallback geometry for
    /// `segment.resident_mesh_batches` (ADR-0466 §2).
    fn prepare_resident_meshes(
        &mut self,
        segment: &DrawSegment,
        path_cache: Option<&crate::record::path_cache::PathCache>,
        device: &Arc<wgpu::Device>,
        encoder: &mut crate::device::encoder::FrameEncoder,
        pipelines: &mut PipelineSet,
        resources: &mut GpuResources,
    ) -> crate::error::Result<Option<PreparedResidentMeshes>> {
        use crate::record::command_ir::ClipUniform;
        const CLIP_BYTES: usize = std::mem::size_of::<ClipUniform>();
        const CLIP_INDEX_THRESHOLD: usize = 8;

        let Some(path_cache) = path_cache else {
            return Ok(None);
        };
        if segment.resident_mesh_batches.is_empty() || segment.resident_mesh_instances.is_empty() {
            return Ok(None);
        }

        let mut batch_clip_slots: smallvec::SmallVec<[u32; 8]> = smallvec::SmallVec::new();
        batch_clip_slots
            .try_reserve_exact(segment.resident_mesh_batches.len())
            .map_err(|_| crate::error::Error::PreparedResourceLimit {
                resource: "resident mesh clip slots",
                requested: segment.resident_mesh_batches.len(),
                limit: usize::MAX,
            })?;

        let unclipped_bytes: [u8; CLIP_BYTES] = bytemuck::cast(ClipUniform::from_resolved(
            crate::record::state_stack::ResolvedClip::NONE,
        ));
        let mut unique_uniforms: smallvec::SmallVec<[[u8; CLIP_BYTES]; 2]> =
            smallvec::SmallVec::new();
        #[expect(
            clippy::disallowed_types,
            reason = "ClipUniform bytes carry application-authored clip bounds, radii and transforms, so large segments hash with a per-process random SipHash seed"
        )]
        let mut uniform_slots: Option<std::collections::HashMap<[u8; CLIP_BYTES], u32>> = None;
        let mut any_resident = false;
        let mut any_fallback = false;
        for batch in &segment.resident_mesh_batches {
            if path_cache
                .resident_mesh(batch.slot, batch.generation)
                .is_some()
            {
                any_resident = true;
            } else {
                any_fallback = true;
            }
            let uniform = ClipUniform::from_resolved(batch.clip).for_key(batch.pipeline_key);
            let bytes: [u8; CLIP_BYTES] = bytemuck::cast(uniform);
            let found = if let Some(map) = &uniform_slots {
                map.get(&bytes).copied()
            } else {
                unique_uniforms
                    .iter()
                    .position(|u| u == &bytes)
                    .and_then(|idx| u32::try_from(idx).ok())
            };
            let slot = if let Some(existing) = found {
                existing
            } else {
                let idx = u32::try_from(unique_uniforms.len()).map_err(|_| {
                    crate::error::Error::PreparedResourceLimit {
                        resource: "resident mesh unique clip count",
                        requested: unique_uniforms.len().saturating_add(1),
                        limit: u32::MAX as usize,
                    }
                })?;
                let reused_identity =
                    bytes == unclipped_bytes && self.identity_tess_clip_bind_group.is_some();
                if !reused_identity {
                    resources.reserve_prepared(crate::device::domain::PreparedCost::objects(2))?;
                }
                unique_uniforms.push(bytes);
                if let Some(map) = &mut uniform_slots {
                    map.insert(bytes, idx);
                } else if unique_uniforms.len() > CLIP_INDEX_THRESHOLD {
                    #[expect(
                        clippy::disallowed_types,
                        reason = "SipHash random seed guards application-authored clip uniforms past linear scan threshold"
                    )]
                    let mut map =
                        std::collections::HashMap::with_capacity(unique_uniforms.len() * 2);
                    for (i, u) in unique_uniforms.iter().enumerate() {
                        map.insert(*u, i as u32);
                    }
                    uniform_slots = Some(map);
                }
                idx
            };
            batch_clip_slots.push(slot);
        }

        let mut clip_bindings: smallvec::SmallVec<[DynamicUniformBinding; 2]> =
            smallvec::SmallVec::new();
        clip_bindings
            .try_reserve_exact(unique_uniforms.len())
            .map_err(|_| crate::error::Error::PreparedResourceLimit {
                resource: "resident mesh clip bind groups",
                requested: unique_uniforms.len(),
                limit: usize::MAX,
            })?;
        for uniform_bytes in &unique_uniforms {
            if uniform_bytes == &unclipped_bytes {
                let bg = self
                    .identity_tess_clip_bind_group
                    .get_or_insert_with(|| {
                        use wgpu::util::DeviceExt as _;
                        let buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                            label: Some("Identity Tessellated Clip Uniform"),
                            contents: &unclipped_bytes,
                            usage: wgpu::BufferUsages::UNIFORM,
                        });
                        encoder.count_bind_group_creations(1);
                        device.create_bind_group(&wgpu::BindGroupDescriptor {
                            label: Some("Identity Tessellated Clip Bind Group"),
                            layout: pipelines.shape_cache_mut().clip_bind_group_layout(),
                            entries: &[wgpu::BindGroupEntry {
                                binding: 0,
                                resource: buf.as_entire_binding(),
                            }],
                        })
                    })
                    .clone();
                clip_bindings.push(DynamicUniformBinding::identity(bg));
            } else {
                let binding = resources.uniform_pool_mut().alloc_block(
                    RingBlock::TessellatedClip,
                    uniform_bytes,
                    pipelines.shape_cache_mut().clip_bind_group_layout(),
                );
                clip_bindings.push(binding);
            }
        }

        let instance_buffer = any_resident.then(|| {
            resources
                .buffer_pool_mut()
                .acquire_vertex_buffer_with_belt(
                    device,
                    encoder.untallied(),
                    "Resident Mesh Instance Buffer",
                    bytemuck::cast_slice(&segment.resident_mesh_instances),
                )
                .clone()
        });

        let fallback = if any_fallback {
            let mut fb_vertices: Vec<crate::record::vertex::Vertex> = Vec::new();
            let mut fb_indices: Vec<u32> = Vec::new();
            let mut ranges = Vec::with_capacity(segment.resident_mesh_batches.len());
            for batch in &segment.resident_mesh_batches {
                if path_cache
                    .resident_mesh(batch.slot, batch.generation)
                    .is_some()
                {
                    ranges.push(None);
                    continue;
                }
                let Some((positions, indices)) = path_cache.cpu_mesh(batch.slot, batch.generation)
                else {
                    ranges.push(None);
                    continue;
                };
                let index_start = fb_indices.len() as u32;
                let inst_start = batch.instance_start as usize;
                let inst_end = inst_start.saturating_add(batch.instance_count as usize);
                for inst in &segment.resident_mesh_instances[inst_start..inst_end] {
                    let base_vertex = fb_vertices.len() as u32;
                    let [m00, m01, m10, m11, tx, ty] = inst.affine;
                    fb_vertices.extend(positions.iter().map(|&[x, y]| {
                        crate::record::vertex::Vertex::new(
                            [m00 * x + m10 * y + tx, m01 * x + m11 * y + ty],
                            inst.color,
                            [0.0, 0.0],
                        )
                    }));
                    fb_indices.extend(indices.iter().map(|&i| i + base_vertex));
                }
                let index_count = (fb_indices.len() as u32).saturating_sub(index_start);
                ranges.push((index_count > 0).then_some((index_start, index_count)));
            }
            if fb_indices.is_empty() {
                None
            } else {
                let (vertex_buffer, index_buffer) = resources
                    .buffer_pool_mut()
                    .acquire_vertex_and_index_buffers_with_belt(
                        device,
                        encoder.untallied(),
                        "Resident Mesh Fallback Vertex Buffer",
                        bytemuck::cast_slice(&fb_vertices),
                        "Resident Mesh Fallback Index Buffer",
                        bytemuck::cast_slice(&fb_indices),
                    );
                Some(PreparedResidentFallback {
                    vertex_buffer: vertex_buffer.clone(),
                    index_buffer: index_buffer.clone(),
                    ranges,
                })
            }
        } else {
            None
        };

        Ok(Some(PreparedResidentMeshes {
            instance_buffer,
            clip_bindings,
            batch_clip_slots,
            fallback,
        }))
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "device, pipelines, resources and encoder are independent borrows of the frame's GPU state that the caller holds as separate locals"
    )]
    fn flush_resident_meshes(
        &mut self,
        segment: &DrawSegment,
        range: std::ops::Range<usize>,
        clip: Option<&crate::record::clip_chain::ClipChain>,
        prepared: Option<&PreparedResidentMeshes>,
        path_cache: Option<&crate::record::path_cache::PathCache>,
        viewport_size: (u32, u32),
        device: &Arc<wgpu::Device>,
        pipelines: &mut PipelineSet,
        resources: &mut GpuResources,
        encoder: &mut crate::device::encoder::FrameEncoder,
        target: crate::device::RenderTarget<'_>,
        load: wgpu::LoadOp<wgpu::Color>,
        partial_rect: Option<flui_layer::DamageRect>,
    ) -> crate::error::Result<()> {
        let Some(prepared) = prepared else {
            return Ok(());
        };
        let edges = TessellatedEdges::from_present(
            segment.run_draws_tessellated_edges(&DrawRun::ResidentMesh(range.clone())),
        );
        let stroke_depth = crate::device::samples::StrokeDepth::from_present(
            segment.run_single_coverage_steps(&DrawRun::ResidentMesh(range.clone())) > 0,
        );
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
                "Resident Mesh Render Pass",
                rect,
                stroke_depth,
                load,
            )? {
                let pass_vp = partial_four.att_size();
                let rect_origin = partial_four.origin_in(self.attachment_origin);
                let prev_origin = std::mem::replace(&mut self.attachment_origin, rect_origin);
                let prev_uniform_size = std::mem::replace(&mut self.uniform_size, pass_vp);
                let bg_res = if let Some(clip) = clip {
                    let footprint = crate::replay::clip::MaskFootprint::from_run(
                        segment,
                        &DrawRun::ResidentMesh(range.clone()),
                        pass_vp,
                        self.attachment_origin,
                    );
                    self.prepare_clip_binding(
                        segment, clip, false, footprint, pass_vp, device, pipelines, resources,
                        encoder,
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
                    let mut render_pass =
                        partial_four.open_pass(encoder, "Resident Mesh Render Pass");
                    render_pass.set_bind_group(0, &rect_bg, &[]);
                    let mut stroke_step = 0_u16;
                    self.replay_resident_meshes(
                        segment,
                        range,
                        prepared,
                        path_cache,
                        pass_vp,
                        device,
                        pipelines,
                        &mut render_pass,
                        &mut stroke_step,
                    );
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
                return Ok(());
            }
            let mut render_pass = target.begin_single_sample_pass_with_depth(
                encoder,
                resources,
                "Resident Mesh Render Pass",
                load,
                stroke_depth,
            );
            render_pass.set_bind_group(0, &self.viewport_bind_group, &[]);
            let mut stroke_step = 0_u16;
            self.replay_resident_meshes(
                segment,
                range,
                prepared,
                path_cache,
                viewport_size,
                device,
                pipelines,
                &mut render_pass,
                &mut stroke_step,
            );
            return Ok(());
        }
        let mut render_pass = target.begin_pass(
            encoder,
            PassGpu {
                device,
                pipelines,
                resources,
            },
            "Resident Mesh Render Pass",
            edges,
            stroke_depth,
            load,
        )?;
        render_pass.set_bind_group(0, &self.viewport_bind_group, &[]);
        let mut stroke_step = 0_u16;
        self.replay_resident_meshes(
            segment,
            range,
            prepared,
            path_cache,
            viewport_size,
            device,
            pipelines,
            &mut render_pass,
            &mut stroke_step,
        );
        Ok(())
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "path_cache, device, pipelines, render_pass and stroke_step are disjoint borrows of the active pass"
    )]
    fn replay_resident_meshes(
        &self,
        segment: &DrawSegment,
        range: std::ops::Range<usize>,
        prepared: &PreparedResidentMeshes,
        path_cache: Option<&crate::record::path_cache::PathCache>,
        viewport_size: (u32, u32),
        device: &Arc<wgpu::Device>,
        pipelines: &mut PipelineSet,
        render_pass: &mut crate::device::encoder::CountedPass<'_>,
        stroke_step: &mut u16,
    ) {
        use crate::device::samples::{PassDepth, SingleCoverage};

        let Some(path_cache) = path_cache else {
            return;
        };
        let (full_w, full_h) = viewport_size;
        let pass_depth = render_pass.stroke_depth();
        render_pass.set_viewport(0.0, 0.0, full_w as f32, full_h as f32, 0.0, 1.0);

        let mut active_clip_slot: Option<u32> = None;
        let mut active_pipeline: Option<(bool, PipelineKey, PassDepth)> = None;
        let mut instance_slot_bound = false;
        let mut fallback_buffers_bound = false;
        let mut custom_depth_vp = false;

        for (offset, (batch, &clip_slot)) in segment.resident_mesh_batches[range.clone()]
            .iter()
            .zip(&prepared.batch_clip_slots[range.clone()])
            .enumerate()
        {
            if !set_clamped_scissor(
                render_pass,
                batch.scissor,
                (full_w, full_h),
                self.attachment_origin,
            ) {
                continue;
            }
            if active_clip_slot != Some(clip_slot) {
                prepared.clip_bindings[clip_slot as usize].bind(1, render_pass);
                active_clip_slot = Some(clip_slot);
            }
            let depth = PassDepth::for_draw(pass_depth, batch.single_coverage);
            if let Some(mesh) = path_cache.resident_mesh(batch.slot, batch.generation)
                && let Some(instance_buffer) = prepared.instance_buffer.as_ref()
            {
                if active_pipeline != Some((true, batch.pipeline_key, depth)) {
                    let pipeline = pipelines.resident_shape_pipeline(
                        device,
                        batch.pipeline_key,
                        render_pass.samples(),
                        depth,
                    );
                    render_pass.set_pipeline(pipeline);
                    active_pipeline = Some((true, batch.pipeline_key, depth));
                }
                if depth == PassDepth::SingleCoverage {
                    *stroke_step = stroke_step
                        .checked_add(1)
                        .expect("BUG: pass_end caps single-coverage steps at u16::MAX");
                    let z = SingleCoverage::depth_for_step(*stroke_step);
                    render_pass.set_viewport(0.0, 0.0, full_w as f32, full_h as f32, z, z);
                    custom_depth_vp = true;
                } else if custom_depth_vp {
                    render_pass.set_viewport(0.0, 0.0, full_w as f32, full_h as f32, 0.0, 1.0);
                    custom_depth_vp = false;
                }
                render_pass.set_vertex_buffer(0, mesh.positions.slice(..));
                if !instance_slot_bound {
                    render_pass.set_vertex_buffer(1, instance_buffer.slice(..));
                    instance_slot_bound = true;
                }
                fallback_buffers_bound = false;
                render_pass.set_index_buffer(mesh.indices.slice(..), wgpu::IndexFormat::Uint32);
                let start = batch.instance_start;
                let end = start + batch.instance_count;
                render_pass.draw_indexed(0..mesh.index_count, 0, start..end);
            } else if let Some(fallback) = prepared.fallback.as_ref()
                && let Some((index_start, index_count)) = fallback.ranges[range.start + offset]
            {
                if active_pipeline != Some((false, batch.pipeline_key, depth)) {
                    let pipeline = pipelines.shape_pipeline(
                        device,
                        batch.pipeline_key,
                        render_pass.samples(),
                        depth,
                    );
                    render_pass.set_pipeline(pipeline);
                    active_pipeline = Some((false, batch.pipeline_key, depth));
                }
                if depth == PassDepth::SingleCoverage {
                    *stroke_step = stroke_step
                        .checked_add(1)
                        .expect("BUG: pass_end caps single-coverage steps at u16::MAX");
                    let z = SingleCoverage::depth_for_step(*stroke_step);
                    render_pass.set_viewport(0.0, 0.0, full_w as f32, full_h as f32, z, z);
                    custom_depth_vp = true;
                } else if custom_depth_vp {
                    render_pass.set_viewport(0.0, 0.0, full_w as f32, full_h as f32, 0.0, 1.0);
                    custom_depth_vp = false;
                }
                if !fallback_buffers_bound {
                    render_pass.set_vertex_buffer(0, fallback.vertex_buffer.slice(..));
                    render_pass.set_index_buffer(
                        fallback.index_buffer.slice(..),
                        wgpu::IndexFormat::Uint32,
                    );
                    fallback_buffers_bound = true;
                }
                render_pass.draw_indexed(index_start..index_start + index_count, 0, 0..1);
            }
        }
        if custom_depth_vp {
            render_pass.set_viewport(0.0, 0.0, full_w as f32, full_h as f32, 0.0, 1.0);
        }
    }

    // =========================================================================
    // Segment-cached images
    // =========================================================================

    /// Drops the image bindings whose texture `cache` evicted or placed
    /// again, so no binding keeps an evicted texture alive.
    pub(crate) fn retain_placed_image_bindings(
        &mut self,
        cache: &crate::resources::texture_cache::TextureCache,
    ) {
        self.image_bindings.retain_placed(cache);
    }

    pub(super) fn prepare_segment_cached_images(
        &mut self,
        segment: &DrawSegment,
        device: &Arc<wgpu::Device>,
        encoder: &mut crate::device::encoder::FrameEncoder,
        pipelines: &mut PipelineSet,
        resources: &mut GpuResources,
    ) -> Option<PreparedCachedImages> {
        if segment.cached_images.is_empty() {
            return None;
        }
        self.texture_batch.clear();

        let sdr = resources.texture_cache().sdr_range().clone();
        for draw in &segment.cached_images {
            if draw.filter.is_none() {
                pipelines.ensure_texture_composite(
                    device,
                    draw.mode,
                    crate::device::samples::Samples::One,
                    crate::device::samples::StrokeDepth::Absent,
                );
            }
            // A draw recorded against another placement of its image binds
            // nothing: its UV rectangle names texels the entry no longer holds.
            if let Some(cached) = resources
                .texture_cache_mut()
                .get_at(&draw.key, draw.generation)
                && let Some(view) = cached.tile_view(draw.key.tile())
                && self.image_bindings.ensure_entry(
                    (&draw.key, draw.generation),
                    cached.atlas_page_generation(),
                    (self.image_sampler.bind(), view),
                    cached.range.as_ref().unwrap_or(&sdr),
                    device,
                    &pipelines.texture_bind_group_layout,
                )
            {
                encoder.count_bind_group_creations(1);
            }
            let _ = self.texture_batch.add(draw.instance);
        }

        let instance_bytes = self.texture_batch.as_bytes();
        if instance_bytes.is_empty() {
            self.texture_batch.clear();
            return None;
        }
        let instance_buffer = resources
            .buffer_pool_mut()
            .acquire_vertex_buffer_with_belt(
                device,
                encoder.untallied(),
                "Cached Texture Instance Buffer",
                instance_bytes,
            )
            .clone();
        self.texture_batch.clear();

        Some(PreparedCachedImages { instance_buffer })
    }

    pub(super) fn replay_cached_images_in_pass(
        &self,
        segment: &DrawSegment,
        range: std::ops::Range<usize>,
        viewport_size: (u32, u32),
        pipelines: &PipelineSet,
        render_pass: &mut crate::device::encoder::CountedPass<'_>,
    ) {
        enum BoundTexture<'a> {
            None,
            Atlas(PageGeneration),
            Standalone(&'a crate::resources::texture_cache::TextureKey),
        }

        let (vp_w, vp_h) = viewport_size;
        let mut active_mode: Option<flui_painting::paint::BlendMode> = None;
        let mut bound_texture = BoundTexture::None;
        let mut active_scissor: Option<TexelRect> = None;

        let mut idx = range.start;
        while idx < range.end {
            let first = &segment.cached_images[idx];
            let Some(first_binding) = self.image_bindings.binding(&first.key, first.generation)
            else {
                idx += 1;
                continue;
            };

            let mut end = idx + 1;
            while end < range.end {
                let next = &segment.cached_images[end];
                let same_source = match first_binding {
                    CachedImageBinding::Atlas(page) => matches!(
                        self.image_bindings.binding(&next.key, next.generation),
                        Some(CachedImageBinding::Atlas(p)) if p == page
                    ),
                    CachedImageBinding::Standalone(_) => {
                        next.key == first.key && next.generation == first.generation
                    }
                };
                if same_source
                    && next.scissor == first.scissor
                    && next.mode == first.mode
                    && next.filter.is_none()
                {
                    end += 1;
                } else {
                    break;
                }
            }

            let clamped = scissor_texels(first.scissor, (vp_w, vp_h), self.attachment_origin);
            if let Some(rect) = clamped {
                if active_mode != Some(first.mode) {
                    render_pass.set_pipeline(pipelines.texture_composite_for(
                        first.mode,
                        render_pass.samples(),
                        render_pass.stroke_depth(),
                    ));
                    active_mode = Some(first.mode);
                }
                match *first_binding {
                    CachedImageBinding::Atlas(page) => {
                        if !matches!(bound_texture, BoundTexture::Atlas(p) if p == page)
                            && let Some(atlas_bg) = self.image_bindings.atlas_pages.get(&page)
                        {
                            render_pass.set_bind_group(1, atlas_bg, &[]);
                            bound_texture = BoundTexture::Atlas(page);
                        }
                    }
                    CachedImageBinding::Standalone(ref binding) => {
                        if !matches!(bound_texture, BoundTexture::Standalone(k) if k == &first.key)
                        {
                            render_pass.set_bind_group(1, binding, &[]);
                            bound_texture = BoundTexture::Standalone(&first.key);
                        }
                    }
                }
                if active_scissor != Some(rect) {
                    render_pass.set_scissor(rect);
                    active_scissor = Some(rect);
                }
                render_pass.draw_indexed(0..6, 0, idx as u32..end as u32);
            }
            idx = end;
        }
    }

    /// Flush filtered texture-cache image draws recorded in the segment.
    pub(super) fn flush_segment_cached_images(
        &mut self,
        segment: &DrawSegment,
        range: std::ops::Range<usize>,
        clip_table_binding: &DynamicUniformBinding,
        target: crate::device::RenderTarget<'_>,
        ctx: &mut crate::replay::ReplayContext<'_>,
    ) -> crate::error::Result<()> {
        let pending_images = &segment.cached_images[range];

        if pending_images.is_empty() {
            return Ok(());
        }

        let mut active_texture_id: Option<crate::resources::texture_cache::TextureKey> = None;
        let mut active_texture: Option<(wgpu::TextureView, Option<ImageRangeBinding>)> = None;
        let mut active_scissor: ScissorRect = None;
        let mut active_mode = flui_painting::paint::BlendMode::SrcOver;
        let mut active_filter = None;

        for draw in pending_images {
            let crate::record::command_ir::CachedImageDraw {
                key: texture_id,
                generation,
                instance,
                scissor,
                mode,
                filter,
            } = draw;
            if active_texture_id.as_ref() != Some(texture_id)
                || active_scissor != *scissor
                || active_mode != *mode
                || active_filter != *filter
            {
                if let Some((texture_view, range)) = active_texture.as_ref() {
                    self.flush_cached_texture_batch(
                        TextureBatchDraw {
                            mode: active_mode,
                            target,
                            texture_view,
                            range: range.as_ref(),
                            sampling: BatchSampling::Image,
                            scissor: active_scissor,
                        },
                        active_filter,
                        clip_table_binding,
                        ctx,
                    )?;
                }
                active_texture_id = Some(texture_id.clone());
                active_texture = ctx
                    .resources
                    .texture_cache_mut()
                    .get_at(texture_id, *generation)
                    .and_then(|cached| {
                        let view = cached.tile_view(texture_id.tile())?.clone();
                        Some((view, cached.range.clone()))
                    });
            }

            active_scissor = *scissor;
            active_mode = *mode;
            active_filter = *filter;
            if let Some((texture_view, range)) = active_texture.as_ref()
                && self.texture_batch.add(*instance)
            {
                self.flush_cached_texture_batch(
                    TextureBatchDraw {
                        mode: active_mode,
                        target,
                        texture_view,
                        range: range.as_ref(),
                        sampling: BatchSampling::Image,
                        scissor: active_scissor,
                    },
                    active_filter,
                    clip_table_binding,
                    ctx,
                )?;
            }
        }

        if let Some((texture_view, range)) = active_texture.as_ref() {
            self.flush_cached_texture_batch(
                TextureBatchDraw {
                    mode: active_mode,
                    target,
                    texture_view,
                    range: range.as_ref(),
                    sampling: BatchSampling::Image,
                    scissor: active_scissor,
                },
                active_filter,
                clip_table_binding,
                ctx,
            )?;
        }
        Ok(())
    }

    // =========================================================================
    // External (registered) textures
    // =========================================================================

    /// Enrolls external texture leases for `segment` and uploads one shared
    /// instance buffer so runs can replay inside `"Ordered Geometry Runs"`.
    pub(super) fn prepare_segment_external_images(
        &mut self,
        segment: &DrawSegment,
        device: &Arc<wgpu::Device>,
        encoder: &mut crate::device::encoder::FrameEncoder,
        pipelines: &mut PipelineSet,
        resources: &mut GpuResources,
    ) -> crate::error::Result<Option<wgpu::Buffer>> {
        let draws = &segment.external_images;
        if draws.is_empty() {
            return Ok(None);
        }

        self.external_bindings
            .retain(|_, captured| captured.allocation.is_alive());

        // Pass 1: enroll every external image in the current submission epoch
        // before mutating `self.texture_batch`, so any early `?` error never
        // leaves stale instances in the shared batch.
        for (lease, _, _, sampling) in draws {
            // Built before the pass that draws with it, for the set this
            // segment replays under, whether or not its binding is cached.
            if lease.chroma().is_some() {
                let _ = pipelines.external_yuv(
                    device,
                    crate::device::samples::Samples::One,
                    crate::device::samples::StrokeDepth::Absent,
                );
            }
            let epoch = resources.prepared_epoch();
            let key = (lease.allocation_key(), *sampling);
            let needs_insert = !self
                .external_bindings
                .get(&key)
                .is_some_and(|captured| captured.allocation.matches(lease));
            if needs_insert {
                resources.retain_external_lease(lease.clone())?;
                let charge = resources
                    .reserve_external_binding(crate::device::domain::PreparedCost::objects(1))?;
                self.external_bindings.try_reserve(1).map_err(|source| {
                    crate::error::Error::PreparedResourceAllocation {
                        resource: "external binding cache",
                        source,
                    }
                })?;
                let sampler = match sampling {
                    crate::resources::external_textures::ExternalSampling::Nearest => {
                        self.nearest_sampler.bind()
                    }
                    crate::resources::external_textures::ExternalSampling::Linear => {
                        &self.external_linear_sampler
                    }
                };
                encoder.count_bind_group_creations(1);
                let binding = match lease.chroma() {
                    None => texture_bind_group(
                        device,
                        &pipelines.texture_bind_group_layout,
                        "Captured External Texture Binding",
                        (sampler, lease.view()),
                        resources.texture_cache().sdr_range(),
                    ),
                    Some((chroma, yuv_key)) => {
                        // Filled where it is created and kept for the
                        // replay's life: a frame of video writes no
                        // conversion to the queue.
                        let conversion = self.yuv_conversions.entry(yuv_key).or_insert_with(|| {
                            crate::pipelines::external_yuv::conversion_buffer(device, yuv_key)
                        });
                        device.create_bind_group(&wgpu::BindGroupDescriptor {
                            label: Some("Captured External YUV Binding"),
                            layout: pipelines
                                .external_yuv(
                                    device,
                                    crate::device::samples::Samples::One,
                                    crate::device::samples::StrokeDepth::Absent,
                                )
                                .planes_layout(),
                            entries: &[
                                wgpu::BindGroupEntry {
                                    binding: 0,
                                    resource: wgpu::BindingResource::Sampler(sampler),
                                },
                                wgpu::BindGroupEntry {
                                    binding: 1,
                                    resource: wgpu::BindingResource::TextureView(lease.view()),
                                },
                                wgpu::BindGroupEntry {
                                    binding: 2,
                                    resource: wgpu::BindingResource::TextureView(chroma),
                                },
                                wgpu::BindGroupEntry {
                                    binding: 3,
                                    resource: conversion.as_entire_binding(),
                                },
                            ],
                        })
                    }
                };
                self.external_bindings.insert(
                    key,
                    super::CapturedExternalBinding {
                        allocation: lease.downgrade(),
                        binding,
                        charge: Some(charge),
                        last_enrolled_epoch: epoch,
                    },
                );
            } else {
                let captured = self
                    .external_bindings
                    .get_mut(&key)
                    .expect("BUG: external binding was matched");
                if let Some(ref charge) = captured.charge {
                    if epoch.is_none() || captured.last_enrolled_epoch != epoch {
                        let charge = Arc::clone(charge);
                        resources.retain_external_lease(lease.clone())?;
                        resources.retain_external_binding_charge(&charge)?;
                        captured.last_enrolled_epoch = epoch;
                    }
                } else {
                    resources.retain_external_lease(lease.clone())?;
                    let charge = resources.reserve_external_binding(
                        crate::device::domain::PreparedCost::objects(1),
                    )?;
                    captured.charge = Some(charge);
                    captured.last_enrolled_epoch = epoch;
                }
            }
        }

        // Pass 2: all enrollments succeeded; pack instances into one vertex buffer.
        self.texture_batch.clear();
        for (_, instance, _, _) in draws {
            let _ = self.texture_batch.add(*instance);
        }

        let instance_bytes = self.texture_batch.as_bytes();
        if instance_bytes.is_empty() {
            self.texture_batch.clear();
            return Ok(None);
        }
        let instance_buffer = resources
            .buffer_pool_mut()
            .acquire_vertex_buffer_with_belt(
                device,
                encoder.untallied(),
                "External Texture Instance Buffer",
                instance_bytes,
            )
            .clone();
        self.texture_batch.clear();
        Ok(Some(instance_buffer))
    }

    pub(super) fn replay_external_images_in_pass(
        &self,
        segment: &DrawSegment,
        range: std::ops::Range<usize>,
        viewport_size: (u32, u32),
        pipelines: &PipelineSet,
        render_pass: &mut crate::device::encoder::CountedPass<'_>,
    ) {
        /// The pipeline an external image draws with.
        #[derive(Clone, Copy, PartialEq, Eq)]
        enum Source {
            Straight,
            Premultiplied,
            Yuv,
        }
        let source_of =
            |lease: &crate::resources::external_textures::ExternalAllocationLease,
             instance: &crate::record::instancing::TextureInstance| {
                if lease.chroma().is_some() {
                    Source::Yuv
                } else if matches!(
                    lease.descriptor().alpha,
                    crate::resources::external_textures::ExternalAlpha::Premultiplied
                ) || instance.filters_straight_as_premultiplied()
                {
                    Source::Premultiplied
                } else {
                    Source::Straight
                }
            };
        let (vp_w, vp_h) = viewport_size;
        let mut active_source: Option<Source> = None;
        let mut active_key: Option<(usize, crate::resources::external_textures::ExternalSampling)> =
            None;
        let mut active_scissor: Option<TexelRect> = None;

        let mut idx = range.start;
        while idx < range.end {
            let (lease, instance, scissor, sampling) = &segment.external_images[idx];
            let key = (lease.allocation_key(), *sampling);
            let source = source_of(lease, instance);

            let mut end = idx + 1;
            while end < range.end {
                let (next_lease, next_inst, next_scissor, next_sampling) =
                    &segment.external_images[end];
                let next_key = (next_lease.allocation_key(), *next_sampling);
                if next_key == key
                    && next_scissor == scissor
                    && source_of(next_lease, next_inst) == source
                {
                    end += 1;
                } else {
                    break;
                }
            }

            let clamped = scissor_texels(*scissor, (vp_w, vp_h), self.attachment_origin);
            if let Some(rect) = clamped {
                if active_source != Some(source) {
                    let pipeline = match source {
                        Source::Straight => {
                            &pipelines
                                .runs(render_pass.samples(), render_pass.stroke_depth())
                                .texture
                        }
                        Source::Premultiplied => {
                            &pipelines
                                .runs(render_pass.samples(), render_pass.stroke_depth())
                                .texture_premul
                        }
                        Source::Yuv => pipelines
                            .external_yuv_built(render_pass.samples(), render_pass.stroke_depth())
                            .expect("BUG: the YUV pipeline is built when its binding is enrolled")
                            .pipeline(),
                    };
                    render_pass.set_pipeline(pipeline);
                    active_source = Some(source);
                }
                if active_key != Some(key) {
                    let binding = &self
                        .external_bindings
                        .get(&key)
                        .expect("BUG: external binding was inserted")
                        .binding;
                    render_pass.set_bind_group(1, binding, &[]);
                    active_key = Some(key);
                }
                if active_scissor != Some(rect) {
                    render_pass.set_scissor(rect);
                    active_scissor = Some(rect);
                }
                render_pass.draw_indexed(0..6, 0, idx as u32..end as u32);
            }
            idx = end;
        }
    }

    // =========================================================================
    // Texture-batch flush methods (shared plumbing now lives on self)
    // =========================================================================

    pub(crate) fn flush_texture_batch_premultiplied_with_mode_and_clip(
        &mut self,
        draw: TextureBatchDraw<'_>,
        clip_table_binding: Option<&DynamicUniformBinding>,
        ctx: &mut crate::replay::ReplayContext<'_>,
    ) {
        self.flush_texture_batch_with_filter_binding(draw, None, clip_table_binding, ctx);
    }

    fn flush_cached_texture_batch(
        &mut self,
        draw: TextureBatchDraw<'_>,
        filter: Option<crate::record::image_source::ImageSourceFilter>,
        clip_table_binding: &DynamicUniformBinding,
        ctx: &mut crate::replay::ReplayContext<'_>,
    ) -> crate::error::Result<()> {
        let binding = match filter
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
            Err(error) => {
                self.texture_batch.clear();
                return Err(error);
            }
        };
        self.flush_texture_batch_with_filter_binding(
            draw,
            binding.as_ref(),
            Some(clip_table_binding),
            ctx,
        );
        Ok(())
    }

    fn flush_texture_batch_with_filter_binding(
        &mut self,
        draw: TextureBatchDraw<'_>,
        filter_binding: Option<&wgpu::BindGroup>,
        clip_table_binding: Option<&DynamicUniformBinding>,
        ctx: &mut crate::replay::ReplayContext<'_>,
    ) {
        let TextureBatchDraw {
            mode,
            target,
            texture_view,
            range,
            sampling,
            scissor,
        } = draw;
        let viewport_size = ctx.viewport_size;
        let crate::replay::ReplayContext {
            device,
            pipelines,
            resources,
            encoder,
            ..
        } = ctx;
        let device = *device;
        let pipelines: &mut PipelineSet = pipelines;
        let resources: &mut GpuResources = resources;
        let encoder: &mut crate::device::encoder::FrameEncoder = encoder;
        if self.texture_batch.is_empty() {
            return;
        }

        #[cfg(debug_assertions)]
        tracing::trace!(
            ?mode,
            "GpuReplay::flush_texture_batch_premultiplied_with_mode: {} instances",
            self.texture_batch.len()
        );

        // Ensure the per-mode pipeline is in the cache. The `&mut` borrow of
        // `pipelines` ends at the semicolon; subsequent accesses are `&`.
        if filter_binding.is_none() {
            pipelines.ensure_texture_composite(
                device,
                mode,
                crate::device::samples::Samples::One,
                crate::device::samples::StrokeDepth::Absent,
            );
        }

        let sampler = match sampling {
            BatchSampling::Nearest => self.nearest_sampler.bind(),
            BatchSampling::Linear => self.default_sampler.bind(),
            BatchSampling::Image => self.image_sampler.bind(),
        };
        // Both of these are now `&pipelines` (shared) borrows — no conflict.
        encoder.count_bind_group_creations(1);
        let texture_bind_group = texture_bind_group(
            device,
            &pipelines.texture_bind_group_layout,
            "Texture Composite Bind Group",
            (sampler, texture_view),
            range.unwrap_or_else(|| resources.texture_cache().sdr_range()),
        );

        let instance_buffer = resources
            .buffer_pool_mut()
            .acquire_vertex_buffer_with_belt(
                device,
                encoder.untallied(),
                "Texture Composite Instance Buffer",
                self.texture_batch.as_bytes(),
            )
            .clone();
        let pipeline = if filter_binding.is_some() {
            pipelines.filtered_texture_composite(device, mode)
        } else {
            pipelines.texture_composite_for(
                mode,
                crate::device::samples::Samples::One,
                crate::device::samples::StrokeDepth::Absent,
            )
        };

        let mut render_pass = target.begin_single_sample_pass(
            encoder,
            "Texture Composite Render Pass",
            wgpu::LoadOp::Load,
        );

        render_pass.set_pipeline(pipeline);
        render_pass.set_bind_group(0, &self.viewport_bind_group, &[]);
        render_pass.set_bind_group(1, &texture_bind_group, &[]);
        match clip_table_binding {
            Some(binding) => binding.bind(2, &mut render_pass),
            None => render_pass.set_bind_group(2, &self.identity_clip_table_bind_group, &[0]),
        }
        if let Some(binding) = filter_binding {
            render_pass.set_bind_group(3, binding, &[]);
        }
        render_pass.set_vertex_buffer(0, self.unit_quad_buffer.slice(..));
        render_pass.set_vertex_buffer(1, instance_buffer.slice(..));
        render_pass.set_index_buffer(
            self.unit_quad_index_buffer.slice(..),
            wgpu::IndexFormat::Uint16,
        );

        if set_clamped_scissor(
            &mut render_pass,
            scissor,
            viewport_size,
            self.attachment_origin,
        ) {
            render_pass.draw_indexed(0..6, 0, 0..self.texture_batch.len() as u32);
        }
        drop(render_pass);
        self.texture_batch.clear();
    }
}

mod coverage;
pub(super) mod early_z;
pub(crate) mod ordered;

#[cfg(all(test, feature = "testing"))]
mod image_cache_tests {
    use flui_painting::paint::Image;

    use super::{CachedImageBinding, ImageBindGroupCache};
    use crate::resources::{
        generation::GenerationMint, image_range::ImageRangeBinding, texture_cache::TextureKey,
    };

    /// Two atlas entries of one page share the page's binding, a binding is
    /// taken only for the generation it was made for, a later placement
    /// replaces it, and a reclaim lets every binding and its room go.
    #[test]
    fn image_bind_group_cache_shares_atlas_pages_and_keys_each_binding_by_generation() {
        let (device, queue) = crate::tests::support::noop_device_and_queue();
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Image Cache Test Layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                ImageRangeBinding::layout_entries()[0],
                ImageRangeBinding::layout_entries()[1],
            ],
        });
        let sdr = ImageRangeBinding::sdr(&device, &queue);
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor::default());
        let tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Image Cache Test Texture"),
            size: wgpu::Extent3d {
                width: 4,
                height: 4,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let view = tex.create_view(&wgpu::TextureViewDescriptor::default());

        let key_a = TextureKey::from_image(&Image::from_rgba8(1, 1, vec![255, 0, 0, 255]));
        let key_b = TextureKey::from_image(&Image::from_rgba8(1, 1, vec![0, 255, 0, 255]));
        let key_standalone = TextureKey::from_image(&Image::from_rgba8(2, 2, vec![0; 16]));

        let mint = GenerationMint::default();
        let [page, page_again] = std::array::from_fn(|_| mint.next_page().expect("a fresh mint"));
        let [a, b, standalone, a_again] =
            std::array::from_fn(|_| mint.next().expect("a fresh mint"));

        let mut cache = ImageBindGroupCache::new();
        let source = (&sampler, &view);
        cache.ensure_entry((&key_a, a), Some(page), source, &sdr, &device, &layout);
        cache.ensure_entry((&key_b, b), Some(page), source, &sdr, &device, &layout);
        cache.ensure_entry(
            (&key_standalone, standalone),
            None,
            source,
            &sdr,
            &device,
            &layout,
        );

        assert_eq!(cache.entry_count(), 3);
        assert_eq!(cache.atlas_pages.len(), 1, "one binding for the page");
        assert!(matches!(
            cache.binding(&key_a, a),
            Some(CachedImageBinding::Atlas(p)) if *p == page
        ));
        assert!(matches!(
            cache.binding(&key_b, b),
            Some(CachedImageBinding::Atlas(p)) if *p == page
        ));
        assert!(matches!(
            cache.binding(&key_standalone, standalone),
            Some(CachedImageBinding::Standalone(_))
        ));
        assert!(
            cache.binding(&key_a, a_again).is_none(),
            "a binding serves only the placement it was made for"
        );

        // `a` placed again, on a page made after the first went.
        cache.ensure_entry(
            (&key_a, a_again),
            Some(page_again),
            source,
            &sdr,
            &device,
            &layout,
        );
        assert!(
            cache.binding(&key_a, a).is_none(),
            "the old placement's went"
        );
        assert!(matches!(
            cache.binding(&key_a, a_again),
            Some(CachedImageBinding::Atlas(p)) if *p == page_again
        ));
        assert_eq!(cache.entry_count(), 3);
        assert_eq!(
            cache.atlas_pages.len(),
            2,
            "the new page binds its own texture"
        );

        cache.reclaim();
        assert_eq!(cache.entry_count(), 0);
        assert_eq!(cache.entries.capacity(), 0);
        assert_eq!(cache.atlas_pages.capacity(), 0);
    }
}
