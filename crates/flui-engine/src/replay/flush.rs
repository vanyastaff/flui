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
    pipelines::set::PipelineSet,
    pipelines::variants::PipelineKey,
    pixel_space::{AttachmentOrigin, TexelRect},
    record::command_ir::{DrawRun, DrawSegment, ScissorRect},
    resources::GpuResources,
};

/// Target, sampling, blend mode, and scissor for a texture-batch flush.
#[derive(Clone, Copy)]
pub(crate) struct TextureBatchDraw<'a> {
    pub mode: flui_painting::paint::BlendMode,
    pub target: crate::frame::RenderTarget<'a>,
    pub texture_view: &'a wgpu::TextureView,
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
    clip_bind_groups: smallvec::SmallVec<[wgpu::BindGroup; 2]>,
    batch_clip_slots: smallvec::SmallVec<[u32; 8]>,
}

#[derive(Clone)]
enum CachedImageBinding {
    Atlas(usize),
    Standalone(wgpu::BindGroup),
}

/// Epoch-synchronized cache of shared-atlas and standalone `wgpu::BindGroup`s
/// for decoded images in [`super::GpuReplay`].
pub(crate) struct ImageBindGroupCache {
    epoch: u64,
    atlas_pages: Vec<Option<wgpu::BindGroup>>,
    entries: rustc_hash::FxHashMap<crate::resources::texture_cache::TextureKey, CachedImageBinding>,
}

impl ImageBindGroupCache {
    pub(crate) fn new() -> Self {
        Self {
            epoch: u64::MAX,
            atlas_pages: Vec::new(),
            entries: rustc_hash::FxHashMap::default(),
        }
    }

    pub(crate) fn sync_epoch(&mut self, cache_epoch: u64) {
        if self.epoch != cache_epoch {
            self.epoch = cache_epoch;
            self.atlas_pages.clear();
            self.entries.clear();
        }
    }

    pub(crate) fn reclaim(&mut self, level: flui_foundation::memory::MemoryPressureLevel) {
        self.entries.clear();
        if level == flui_foundation::memory::MemoryPressureLevel::Critical {
            self.entries.shrink_to_fit();
            self.atlas_pages.clear();
            self.atlas_pages.shrink_to_fit();
        }
    }

    fn ensure_entry(
        &mut self,
        key: &crate::resources::texture_cache::TextureKey,
        atlas_page: Option<usize>,
        view: &wgpu::TextureView,
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        sampler: &wgpu::Sampler,
    ) {
        if self.entries.contains_key(key) {
            return;
        }
        if let Some(page_idx) = atlas_page {
            if self.atlas_pages.len() <= page_idx {
                self.atlas_pages.resize_with(page_idx + 1, || None);
            }
            if self.atlas_pages[page_idx].is_none() {
                self.atlas_pages[page_idx] =
                    Some(device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("Shared Atlas Texture Bind Group"),
                        layout,
                        entries: &[
                            wgpu::BindGroupEntry {
                                binding: 0,
                                resource: wgpu::BindingResource::Sampler(sampler),
                            },
                            wgpu::BindGroupEntry {
                                binding: 1,
                                resource: wgpu::BindingResource::TextureView(view),
                            },
                        ],
                    }));
            }
            self.entries
                .insert(key.clone(), CachedImageBinding::Atlas(page_idx));
        } else {
            let binding = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("Cached Texture Bind Group"),
                layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::Sampler(sampler),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(view),
                    },
                ],
            });
            self.entries
                .insert(key.clone(), CachedImageBinding::Standalone(binding));
        }
    }

    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn entry_count(&self) -> usize {
        self.entries.len()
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
        encoder: &mut crate::frame::encoder::FrameEncoder,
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

    fn bind(&self, pass: &mut crate::frame::encoder::CountedPass<'_>) {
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
    render_pass: &mut crate::frame::encoder::CountedPass<'_>,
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
        encoder: &mut crate::frame::encoder::FrameEncoder,
        pipelines: &mut PipelineSet,
        resources: &mut GpuResources,
    ) -> crate::error::Result<Option<PreparedTess>> {
        use crate::record::command_ir::ClipUniform;
        const CLIP_BYTES: usize = std::mem::size_of::<ClipUniform>();
        const CLIP_INDEX_THRESHOLD: usize = 8;

        if segment.vertices.is_empty() || segment.tess_batches.is_empty() {
            return Ok(None);
        }

        let slots_cpu_bytes = segment
            .tess_batches
            .len()
            .checked_mul(std::mem::size_of::<u32>())
            .ok_or(crate::error::Error::PreparedResourceLimit {
                resource: "tessellated clip slot bytes",
                requested: usize::MAX,
                limit: usize::MAX - 1,
            })?;
        resources.reserve_prepared(crate::device::domain::PreparedCost {
            gpu_bytes: 0,
            cpu_bytes: slots_cpu_bytes,
            objects: 0,
        })?;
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
            let uniform = ClipUniform::from_resolved(batch.clip);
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
                let next_unique = unique_uniforms.len() + 1;
                let map_entry_bytes = std::mem::size_of::<([u8; CLIP_BYTES], u32)>() + 16;
                let extra_map_bytes = match next_unique.cmp(&(CLIP_INDEX_THRESHOLD + 1)) {
                    std::cmp::Ordering::Equal => next_unique * 2 * map_entry_bytes,
                    std::cmp::Ordering::Greater => map_entry_bytes,
                    std::cmp::Ordering::Less => 0,
                };
                let reused_identity =
                    bytes == unclipped_bytes && self.identity_tess_clip_bind_group.is_some();
                resources.reserve_prepared(crate::device::domain::PreparedCost {
                    gpu_bytes: if reused_identity { 0 } else { CLIP_BYTES },
                    cpu_bytes: std::mem::size_of::<wgpu::BindGroup>()
                        + CLIP_BYTES
                        + extra_map_bytes,
                    objects: if reused_identity { 0 } else { 2 },
                })?;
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
        // Build each distinct clip bind group BEFORE the vertex/index buffers:
        // `alloc` needs the resources borrow and every tessellated batch lands
        // in one submit, so distinct clips keep distinct ring offsets while
        // batches sharing a clip reuse one uniform slice and one bind group.
        let mut clip_bind_groups: smallvec::SmallVec<[wgpu::BindGroup; 2]> =
            smallvec::SmallVec::new();
        clip_bind_groups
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
                clip_bind_groups.push(bg);
            } else {
                let uniform_slice = resources.uniform_pool_mut().alloc(uniform_bytes);
                clip_bind_groups.push(device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("Tessellated Clip Bind Group"),
                    layout: pipelines.shape_cache_mut().clip_bind_group_layout(),
                    entries: &[wgpu::BindGroupEntry {
                        binding: 0,
                        resource: uniform_slice.as_binding_resource(),
                    }],
                }));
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
            clip_bind_groups,
            batch_clip_slots,
        }))
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "device, pipelines and encoder are independent borrows of the frame's GPU state that the caller holds as separate locals"
    )]
    fn flush_tessellated_geometry(
        &self,
        segment: &DrawSegment,
        range: std::ops::Range<usize>,
        prepared: Option<&PreparedTess>,
        viewport_size: (u32, u32),
        device: &Arc<wgpu::Device>,
        pipelines: &mut PipelineSet,
        encoder: &mut crate::frame::encoder::FrameEncoder,
        target: crate::frame::RenderTarget<'_>,
        load: wgpu::LoadOp<wgpu::Color>,
    ) {
        let Some(prepared) = prepared else {
            return;
        };
        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Shape Render Pass"),
            color_attachments: &[Some(target.color_attachment(load))],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });

        render_pass.set_bind_group(0, &self.viewport_bind_group, &[]);
        self.replay_tessellated_geometry(
            segment,
            range,
            prepared,
            viewport_size,
            device,
            pipelines,
            &mut render_pass,
        );
    }

    fn replay_tessellated_geometry(
        &self,
        segment: &DrawSegment,
        range: std::ops::Range<usize>,
        prepared: &PreparedTess,
        viewport_size: (u32, u32),
        device: &Arc<wgpu::Device>,
        pipelines: &mut PipelineSet,
        render_pass: &mut crate::frame::encoder::CountedPass<'_>,
    ) {
        render_pass.set_vertex_buffer(0, prepared.vertex_buffer.slice(..));
        render_pass.set_index_buffer(prepared.index_buffer.slice(..), wgpu::IndexFormat::Uint32);

        let (full_w, full_h) = viewport_size;

        // Pin the viewport to (full_w, full_h) so that NDC [-1,+1] always maps to
        // exactly the requested viewport extent, regardless of the wgpu attachment
        // size.  Without this explicit set, wgpu's default viewport equals the
        // attachment dimensions — which diverges from full_w/full_h when rendering
        // into a pooled texture whose bucket is larger than the viewport.
        // Setting it explicitly is a no-op for the normal case where attachment ==
        // viewport, but is load-bearing for an oversized bucket.
        render_pass.set_viewport(0.0, 0.0, full_w as f32, full_h as f32, 0.0, 1.0);

        let mut active_key: Option<PipelineKey> = None;
        let mut active_clip_slot: Option<u32> = None;
        for (batch, &clip_slot) in segment.tess_batches[range.clone()]
            .iter()
            .zip(&prepared.batch_clip_slots[range])
        {
            if active_key != Some(batch.pipeline_key) {
                // `pipelines` and `device` are disjoint from the encoder/render_pass
                // borrows — no borrow conflict.
                let pipeline = pipelines.shape_pipeline(device, batch.pipeline_key);
                render_pass.set_pipeline(pipeline);
                active_key = Some(batch.pipeline_key);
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
                render_pass.set_bind_group(1, &prepared.clip_bind_groups[clip_slot as usize], &[]);
                active_clip_slot = Some(clip_slot);
            }

            let start = batch.index_start;
            let end = start + batch.index_count;
            render_pass.draw_indexed(start..end, 0, 0..1);
        }
    }

    // =========================================================================
    // Segment-cached images
    // =========================================================================

    pub(crate) fn sync_texture_bind_group_epoch(&mut self, cache_epoch: u64) {
        self.image_bindings.sync_epoch(cache_epoch);
    }

    pub(super) fn prepare_segment_cached_images(
        &mut self,
        segment: &DrawSegment,
        device: &Arc<wgpu::Device>,
        encoder: &mut crate::frame::encoder::FrameEncoder,
        pipelines: &mut PipelineSet,
        resources: &mut GpuResources,
    ) -> Option<PreparedCachedImages> {
        self.sync_texture_bind_group_epoch(resources.texture_cache().bind_group_epoch());
        if segment.cached_images.is_empty() {
            return None;
        }
        self.texture_batch.clear();

        for draw in &segment.cached_images {
            if draw.filter.is_none() {
                pipelines.ensure_texture_composite(device, draw.mode);
            }
            if let Some(cached) = resources.texture_cache_mut().get(&draw.key)
                && let Some(view) = cached.tile_view(draw.key.tile())
            {
                self.image_bindings.ensure_entry(
                    &draw.key,
                    cached.atlas_page(),
                    view,
                    device,
                    &pipelines.texture_bind_group_layout,
                    &self.image_sampler,
                );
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
        render_pass: &mut crate::frame::encoder::CountedPass<'_>,
    ) {
        enum BoundTexture<'a> {
            None,
            Atlas(usize),
            Standalone(&'a crate::resources::texture_cache::TextureKey),
        }

        let (vp_w, vp_h) = viewport_size;
        let mut active_mode: Option<flui_painting::paint::BlendMode> = None;
        let mut bound_texture = BoundTexture::None;
        let mut active_scissor: Option<TexelRect> = None;

        let mut idx = range.start;
        while idx < range.end {
            let first = &segment.cached_images[idx];
            let Some(first_binding) = self.image_bindings.entries.get(&first.key) else {
                idx += 1;
                continue;
            };

            let mut end = idx + 1;
            while end < range.end {
                let next = &segment.cached_images[end];
                let same_source = match first_binding {
                    CachedImageBinding::Atlas(page_idx) => matches!(
                        self.image_bindings.entries.get(&next.key),
                        Some(CachedImageBinding::Atlas(p)) if p == page_idx
                    ),
                    CachedImageBinding::Standalone(_) => next.key == first.key,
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
                    render_pass.set_pipeline(pipelines.texture_composite_for(first.mode));
                    active_mode = Some(first.mode);
                }
                match *first_binding {
                    CachedImageBinding::Atlas(page_idx) => {
                        if !matches!(bound_texture, BoundTexture::Atlas(p) if p == page_idx)
                            && let Some(Some(atlas_bg)) =
                                self.image_bindings.atlas_pages.get(page_idx)
                        {
                            render_pass.set_bind_group(1, atlas_bg, &[]);
                            bound_texture = BoundTexture::Atlas(page_idx);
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
        clip_table_binding: &wgpu::BindGroup,
        target: crate::frame::RenderTarget<'_>,
        ctx: &mut crate::replay::ReplayContext<'_>,
    ) -> crate::error::Result<()> {
        let pending_images = &segment.cached_images[range];

        if pending_images.is_empty() {
            return Ok(());
        }

        let mut active_texture_id: Option<crate::resources::texture_cache::TextureKey> = None;
        let mut active_texture_view: Option<wgpu::TextureView> = None;
        let mut active_scissor: ScissorRect = None;
        let mut active_mode = flui_painting::paint::BlendMode::SrcOver;
        let mut active_filter = None;

        for draw in pending_images {
            let crate::record::command_ir::CachedImageDraw {
                key: texture_id,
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
                if let Some(texture_view) = active_texture_view.as_ref() {
                    self.flush_cached_texture_batch(
                        TextureBatchDraw {
                            mode: active_mode,
                            target,
                            texture_view,
                            sampling: BatchSampling::Image,
                            scissor: active_scissor,
                        },
                        active_filter,
                        clip_table_binding,
                        ctx,
                    )?;
                }
                active_texture_id = Some(texture_id.clone());
                active_texture_view = ctx
                    .resources
                    .texture_cache_mut()
                    .get(texture_id)
                    .and_then(|cached| cached.tile_view(texture_id.tile()).cloned());
            }

            active_scissor = *scissor;
            active_mode = *mode;
            active_filter = *filter;
            if let Some(texture_view) = active_texture_view.as_ref()
                && self.texture_batch.add(*instance)
            {
                self.flush_cached_texture_batch(
                    TextureBatchDraw {
                        mode: active_mode,
                        target,
                        texture_view,
                        sampling: BatchSampling::Image,
                        scissor: active_scissor,
                    },
                    active_filter,
                    clip_table_binding,
                    ctx,
                )?;
            }
        }

        if let Some(texture_view) = active_texture_view.as_ref() {
            self.flush_cached_texture_batch(
                TextureBatchDraw {
                    mode: active_mode,
                    target,
                    texture_view,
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
        encoder: &mut crate::frame::encoder::FrameEncoder,
        pipelines: &mut PipelineSet,
        resources: &mut GpuResources,
    ) -> crate::error::Result<Option<wgpu::Buffer>> {
        let draws = &segment.external_images;
        if draws.is_empty() {
            return Ok(None);
        }

        // Pass 1: enroll every external image in the current submission epoch
        // before mutating `self.texture_batch`, so any early `?` error never
        // leaves stale instances in the shared batch.
        for (lease, _, _, sampling) in draws {
            // Built before the pass that draws with it, for the set this
            // segment replays under, whether or not its binding is cached.
            if lease.chroma().is_some() {
                let _ = pipelines.external_yuv(device);
            }
            let epoch = resources.prepared_epoch();
            let key = (lease.allocation_key(), *sampling);
            if !self.external_bindings.contains_key(&key) {
                resources.retain_external_lease(lease.clone())?;
                let requested = std::mem::size_of::<(
                    super::CapturedExternalBinding,
                    (usize, crate::resources::external_textures::ExternalSampling),
                )>();
                let charge =
                    resources.reserve_external_binding(crate::device::domain::PreparedCost {
                        gpu_bytes: 0,
                        cpu_bytes: requested,
                        objects: 1,
                    })?;
                self.external_bindings.try_reserve(1).map_err(|source| {
                    crate::error::Error::PreparedResourceAllocation {
                        resource: "external binding cache",
                        source,
                    }
                })?;
                let sampler = match sampling {
                    crate::resources::external_textures::ExternalSampling::Nearest => {
                        &self.nearest_sampler
                    }
                    crate::resources::external_textures::ExternalSampling::Linear => {
                        &self.external_linear_sampler
                    }
                };
                let binding = match lease.chroma() {
                    None => device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("Captured External Texture Binding"),
                        layout: &pipelines.texture_bind_group_layout,
                        entries: &[
                            wgpu::BindGroupEntry {
                                binding: 0,
                                resource: wgpu::BindingResource::Sampler(sampler),
                            },
                            wgpu::BindGroupEntry {
                                binding: 1,
                                resource: wgpu::BindingResource::TextureView(lease.view()),
                            },
                        ],
                    }),
                    Some((chroma, yuv_key)) => {
                        // Filled where it is created and kept for the
                        // replay's life: a frame of video writes no
                        // conversion to the queue.
                        let conversion = self.yuv_conversions.entry(yuv_key).or_insert_with(|| {
                            crate::pipelines::external_yuv::conversion_buffer(device, yuv_key)
                        });
                        device.create_bind_group(&wgpu::BindGroupDescriptor {
                            label: Some("Captured External YUV Binding"),
                            layout: pipelines.external_yuv(device).planes_layout(),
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
                        _lease: lease.clone(),
                        binding,
                        charge,
                        last_enrolled_epoch: epoch,
                    },
                );
            }
            let captured = self
                .external_bindings
                .get_mut(&key)
                .expect("BUG: external binding was inserted");
            if epoch.is_none() || captured.last_enrolled_epoch != epoch {
                resources.retain_external_lease(lease.clone())?;
                resources.retain_external_binding_charge(&captured.charge)?;
                captured.last_enrolled_epoch = epoch;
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
        render_pass: &mut crate::frame::encoder::CountedPass<'_>,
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
                        Source::Straight => &pipelines.instanced_texture,
                        Source::Premultiplied => &pipelines.instanced_texture_premul,
                        Source::Yuv => pipelines
                            .external_yuv_built()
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

    /// Opens a freshly acquired 4x MSAA attachment for a frame that loads its
    /// destination: one pass, cleared to transparent, that draws `source`, a
    /// single-sample copy of the destination, so `LoadOp::Load` preserves
    /// prior pixels (ADR-0454 §2), and then the frame's background `clears`
    /// with blending off (ADR-0469 §2).
    #[expect(
        clippy::too_many_arguments,
        reason = "matches flush_texture_batch_premultiplied"
    )]
    pub(crate) fn seed_msaa(
        &mut self,
        device: &Arc<wgpu::Device>,
        queue: &Arc<wgpu::Queue>,
        pipelines: &mut PipelineSet,
        resources: &mut GpuResources,
        viewport_size: (u32, u32),
        encoder: &mut crate::frame::encoder::FrameEncoder,
        target: crate::frame::RenderTarget<'_>,
        source_view: &wgpu::TextureView,
        clears: &[crate::record::command_ir::BackgroundClearOp],
    ) {
        let prev_origin = std::mem::replace(
            &mut self.attachment_origin,
            crate::pixel_space::AttachmentOrigin::ROOT,
        );
        let clears =
            self.prepare_background_clears(device, pipelines, resources, viewport_size, clears);
        let prev_size = std::mem::replace(&mut self.uniform_size, viewport_size);
        let prev_binding = self.viewport_bind_group.clone();
        let _ = self.prepare_viewport_binding(device, pipelines, resources);
        let bounds = flui_foundation::geometry::Rect::from_xywh(
            0.0,
            0.0,
            f64::from(viewport_size.0),
            f64::from(viewport_size.1),
        );
        self.texture_batch.clear();
        let _ = self.texture_batch.add(
            crate::record::instancing::TextureInstance::with_uv_tint_f32(
                bounds,
                [0.0, 0.0, 1.0, 1.0],
                [1.0, 1.0, 1.0, 1.0],
            ),
        );
        self.flush_texture_batch_with_blend(
            device,
            queue,
            pipelines,
            resources,
            viewport_size,
            encoder,
            target,
            source_view,
            None,
            true,
            None,
            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
            &clears,
        );
        self.attachment_origin = prev_origin;
        self.uniform_size = prev_size;
        self.viewport_bind_group = prev_binding;
    }

    /// Shared body for texture-batch flush methods.
    ///
    /// `premultiplied` selects the blend pipeline: `false` = straight-alpha
    /// (decoded images), `true` = premultiplied source-over (offscreen-layer
    /// composites). `then` is drawn after the batch, in the same pass.
    #[expect(clippy::too_many_arguments, reason = "internal flush plumbing")]
    fn flush_texture_batch_with_blend(
        &mut self,
        device: &Arc<wgpu::Device>,
        _queue: &Arc<wgpu::Queue>,
        pipelines: &PipelineSet,
        resources: &mut GpuResources,
        viewport_size: (u32, u32),
        encoder: &mut crate::frame::encoder::FrameEncoder,
        target: crate::frame::RenderTarget<'_>,
        texture_view: &wgpu::TextureView,
        scissor: ScissorRect,
        premultiplied: bool,
        captured_binding: Option<&wgpu::BindGroup>,
        load: wgpu::LoadOp<wgpu::Color>,
        then: &crate::replay::background_clear::PreparedClears,
    ) {
        if self.texture_batch.is_empty() {
            return;
        }

        #[cfg(debug_assertions)]
        tracing::trace!(
            "GpuReplay::flush_texture_batch: {} instances",
            self.texture_batch.len()
        );

        let texture_bind_group = captured_binding.cloned().unwrap_or_else(|| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("Texture Instance Bind Group"),
                layout: &pipelines.texture_bind_group_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::Sampler(&self.default_sampler),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(texture_view),
                    },
                ],
            })
        });

        let instance_buffer = resources
            .buffer_pool_mut()
            .acquire_vertex_buffer_with_belt(
                device,
                encoder.untallied(),
                "Texture Instance Buffer",
                self.texture_batch.as_bytes(),
            )
            .clone();

        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Instanced Texture Render Pass"),
            color_attachments: &[Some(target.color_attachment(load))],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });

        // Offscreen-layer composites use the premultiplied pipeline; normal
        // decoded-image draws use straight alpha.
        let pipeline = if premultiplied {
            &pipelines.instanced_texture_premul
        } else {
            &pipelines.instanced_texture
        };
        render_pass.set_pipeline(pipeline);
        render_pass.set_bind_group(0, &self.viewport_bind_group, &[]);
        render_pass.set_bind_group(1, &texture_bind_group, &[]);
        render_pass.set_bind_group(2, &self.identity_clip_table_bind_group, &[]);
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
        then.draw(&mut render_pass);
        drop(render_pass);
        self.texture_batch.clear();
    }

    pub(crate) fn flush_texture_batch_premultiplied_with_mode_and_clip(
        &mut self,
        draw: TextureBatchDraw<'_>,
        clip_table_binding: Option<&wgpu::BindGroup>,
        ctx: &mut crate::replay::ReplayContext<'_>,
    ) {
        self.flush_texture_batch_with_filter_binding(draw, None, clip_table_binding, ctx);
    }

    fn flush_cached_texture_batch(
        &mut self,
        draw: TextureBatchDraw<'_>,
        filter: Option<crate::filters::image_source::ImageSourceFilter>,
        clip_table_binding: &wgpu::BindGroup,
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
        clip_table_binding: Option<&wgpu::BindGroup>,
        ctx: &mut crate::replay::ReplayContext<'_>,
    ) {
        let TextureBatchDraw {
            mode,
            target,
            texture_view,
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
        let encoder: &mut crate::frame::encoder::FrameEncoder = encoder;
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
            pipelines.ensure_texture_composite(device, mode);
        }

        let sampler = match sampling {
            BatchSampling::Nearest => &self.nearest_sampler,
            BatchSampling::Linear => &self.default_sampler,
            BatchSampling::Image => &self.image_sampler,
        };
        // Both of these are now `&pipelines` (shared) borrows — no conflict.
        let texture_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Premultiplied Composite Bind Group"),
            layout: &pipelines.texture_bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(texture_view),
                },
            ],
        });

        let instance_buffer = resources
            .buffer_pool_mut()
            .acquire_vertex_buffer_with_belt(
                device,
                encoder.untallied(),
                "Premultiplied Composite Instance Buffer",
                self.texture_batch.as_bytes(),
            )
            .clone();
        let pipeline = if filter_binding.is_some() {
            pipelines.filtered_texture_composite(device, mode)
        } else {
            pipelines.texture_composite_for(mode)
        };

        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Texture Composite Render Pass"),
            color_attachments: &[Some(target.color_attachment(wgpu::LoadOp::Load))],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });

        render_pass.set_pipeline(pipeline);
        render_pass.set_bind_group(0, &self.viewport_bind_group, &[]);
        render_pass.set_bind_group(1, &texture_bind_group, &[]);
        render_pass.set_bind_group(
            2,
            clip_table_binding.unwrap_or(&self.identity_clip_table_bind_group),
            &[],
        );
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

/// Whether the pass `items` open first resolves the 4x attachment into the
/// destination before anything of the frame copies the destination: the
/// first item is a segment whose first run draws without reading it. A
/// backdrop, a layer, an advanced shape or a destination-reading first run
/// copies the destination before any pass of the run resolves.
pub(crate) fn first_pass_resolves_before_a_read(
    device: &wgpu::Device,
    items: &[crate::record::command_ir::DrawItem],
) -> bool {
    let Some(crate::record::command_ir::DrawItem::Segment(segment)) = items.first() else {
        return false;
    };
    segment.runs.first().is_some_and(|run| {
        !coverage::run_needs_portable(device, segment, run)
            && match &run.kind {
                DrawRun::CachedImage(range) => segment.cached_images[range.clone()]
                    .iter()
                    .all(|draw| draw.filter.is_none()),
                _ => true,
            }
    })
}

mod coverage;
pub(super) mod early_z;
pub(super) mod ordered;

#[cfg(all(test, feature = "testing"))]
mod image_cache_tests {
    use flui_foundation::memory::MemoryPressureLevel;
    use flui_painting::paint::Image;

    use super::{CachedImageBinding, ImageBindGroupCache};
    use crate::resources::texture_cache::TextureKey;

    #[test]
    fn image_bind_group_cache_shares_atlas_pages_and_respects_epoch_and_reclaim() {
        let device = crate::tests::support::noop_device();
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
            ],
        });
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

        let mut cache = ImageBindGroupCache::new();
        cache.sync_epoch(1);
        cache.ensure_entry(&key_a, Some(0), &view, &device, &layout, &sampler);
        cache.ensure_entry(&key_b, Some(0), &view, &device, &layout, &sampler);
        cache.ensure_entry(&key_standalone, None, &view, &device, &layout, &sampler);

        assert_eq!(cache.entry_count(), 3);
        assert_eq!(cache.atlas_pages.len(), 1);
        assert!(matches!(
            cache.entries.get(&key_a),
            Some(CachedImageBinding::Atlas(0))
        ));
        assert!(matches!(
            cache.entries.get(&key_b),
            Some(CachedImageBinding::Atlas(0))
        ));
        assert!(matches!(
            cache.entries.get(&key_standalone),
            Some(CachedImageBinding::Standalone(_))
        ));

        let page_bg_before = cache.atlas_pages[0].clone().expect("page 0 populated");
        cache.reclaim(MemoryPressureLevel::Moderate);
        assert_eq!(cache.entry_count(), 0);
        assert_eq!(
            cache.atlas_pages[0].as_ref(),
            Some(&page_bg_before),
            "moderate reclaim retains shared atlas page bind groups"
        );

        cache.ensure_entry(&key_a, Some(0), &view, &device, &layout, &sampler);
        assert_eq!(cache.entry_count(), 1);

        cache.sync_epoch(2);
        assert_eq!(cache.entry_count(), 0);
        assert_eq!(cache.atlas_pages.len(), 0);

        cache.ensure_entry(&key_standalone, None, &view, &device, &layout, &sampler);
        cache.reclaim(MemoryPressureLevel::Critical);
        assert_eq!(cache.entry_count(), 0);
        assert_eq!(cache.entries.capacity(), 0);
        assert_eq!(cache.atlas_pages.capacity(), 0);
    }
}
