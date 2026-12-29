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

use super::{GpuReplay, ReplayContext, quad};
use crate::{
    device::{domain::PreparedCost, encoder::CountedPass},
    filters::program::ProgramTexturesKey,
    pipelines::effects::GradientKind,
    pipelines::samplers::Tiling,
    pipelines::textures::{TextureCompositeKey, texture_bind_group},
    pipelines::variants::BlendKey,
    pixel_space::{AttachmentOrigin, TexelRect},
    record::blur_plan::Texels,
    record::command_ir::{
        CachedImageDraw, DrawRun, DrawSegment, ExternalImage, ExternalSource, ScissorRect,
        ShownBackdrop, ShownLayer,
    },
    replay::pipeline_set::PipelineSet,
    resources::texture_cache::{TexelRoute, TextureKey},
    resources::{
        GpuResources,
        generation::{Generation, PageGeneration},
        image_range::ImageRangeBinding,
        uniform_pool::DynamicUniformBinding,
    },
    shaders::keys::BlendSources,
};
use flui_painting::paint::BlendMode;

/// A texture of the frame graph that a quad of a segment shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum ShownTexture {
    /// The last texture of the frame's run of a backdrop chain, read between its texels or not.
    Backdrop {
        run: u32,
        bent: bool,
    },
    Layer(ShownLayer),
}

impl ShownTexture {
    fn of(source: &ExternalSource) -> Option<Self> {
        match source {
            ExternalSource::Application(..) => None,
            ExternalSource::Backdrop(shown) => Some(Self::Backdrop {
                run: shown.run,
                bent: shown.reads.is_some(),
            }),
            ExternalSource::Layer(layer, _) => Some(Self::Layer(*layer)),
        }
    }
}

/// The pipeline a quad that shows a texture made outside its segment is drawn by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum QuadShader {
    Texels(TexelRoute),
    /// The two planes of a Y'CbCr image.
    Yuv,
    /// A pane of glass over its backdrop.
    Lens,
}

/// Such a texture as the segment being flushed reads it.
pub(super) struct BeneathBinding {
    shown: ShownTexture,
    /// The texels it holds.
    holds: Texels,
    binding: wgpu::BindGroup,
}

/// An open pass, and what the runs drawn in it read beside it.
struct OpenPass<'e, 'g> {
    pass: CountedPass<'e>,
    /// The size of its attachment in texels.
    size: (u32, u32),
    /// Finds a pipeline of `pipelines` a run is the first to bind.
    device: &'g wgpu::Device,
    /// The pipelines of its attachment's format.
    pipelines: &'g mut PipelineSet,
}

/// Target, sampling, blend mode, and scissor for a texture-batch flush.
#[derive(Clone, Copy)]
pub(crate) struct TextureBatchDraw<'a> {
    pub mode: BlendMode,
    /// How the texels of `texture_view` are read.
    pub route: TexelRoute,
    pub target: crate::device::RenderTarget<'a>,
    pub texture_view: &'a wgpu::TextureView,
    /// The range of the image `texture_view` holds; `None` for a texture that
    /// is not an image with a range, which binds the cache's SDR range.
    pub range: Option<&'a ImageRangeBinding>,
    pub sampling: wgpu::FilterMode,
    pub scissor: ScissorRect,
    /// Whether the quads are panes of glass that bend what they show (`record::lens`).
    pub bends: bool,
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
    entries: rustc_hash::FxHashMap<TextureKey, (Generation, CachedImageBinding)>,
    /// The binding of an image to an image shader, by how it is tiled.
    tiled: rustc_hash::FxHashMap<(TextureKey, Tiling), (Generation, wgpu::BindGroup)>,
    /// The binding of the images a program reads, placed as the key says.
    programs: rustc_hash::FxHashMap<ProgramTexturesKey, wgpu::BindGroup>,
}

impl ImageBindGroupCache {
    /// The most bindings of programs kept: a program that is given another
    /// image each frame makes one a frame, as long as its images stay.
    const MAX_PROGRAMS: usize = 64;

    pub(crate) fn new() -> Self {
        Self {
            atlas_pages: rustc_hash::FxHashMap::default(),
            entries: rustc_hash::FxHashMap::default(),
            tiled: rustc_hash::FxHashMap::default(),
            programs: rustc_hash::FxHashMap::default(),
        }
    }

    /// Drops every binding whose texture `cache` no longer holds at the
    /// generation it was made for, and every page binding of a page it
    /// dropped.
    pub(crate) fn retain_placed(&mut self, cache: &crate::resources::texture_cache::TextureCache) {
        self.entries
            .retain(|key, (generation, _)| cache.is_placed(key, *generation));
        self.atlas_pages.retain(|page, _| cache.holds_page(*page));
        self.tiled
            .retain(|(key, _), (generation, _)| cache.is_placed(key, *generation));
        self.programs.retain(|images, _| {
            images
                .iter()
                .flatten()
                .all(|(key, generation, _)| cache.is_placed(key, *generation))
        });
    }

    pub(crate) fn reclaim(&mut self) {
        self.entries.clear();
        self.entries.shrink_to_fit();
        self.atlas_pages.clear();
        self.atlas_pages.shrink_to_fit();
        self.tiled.clear();
        self.tiled.shrink_to_fit();
        self.programs.clear();
        self.programs.shrink_to_fit();
    }

    /// The binding of `key`'s texture at `generation`; `None` when none was
    /// made for that placement.
    fn binding(&self, key: &TextureKey, generation: Generation) -> Option<&CachedImageBinding> {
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
        (key, generation): (&TextureKey, Generation),
        atlas_page: Option<PageGeneration>,
        source: (&wgpu::Sampler, &wgpu::TextureView),
        range: &ImageRangeBinding,
        device: &wgpu::Device,
        layout: &crate::device::pipeline_table::GroupLayout,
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

    /// The binding of an image shader's image as `read` reads it; `None` where
    /// none was made for the placement `generation`.
    fn tiled(
        &self,
        read: &(TextureKey, Tiling),
        generation: Generation,
    ) -> Option<wgpu::BindGroup> {
        let (made_for, binding) = self.tiled.get(read)?;
        (*made_for == generation).then(|| binding.clone())
    }

    fn keep_tiled(
        &mut self,
        read: (TextureKey, Tiling),
        generation: Generation,
        binding: wgpu::BindGroup,
    ) {
        self.tiled.insert(read, (generation, binding));
    }

    /// The binding of the images a program reads; `None` where none is kept.
    fn of_program(&self, images: &ProgramTexturesKey) -> Option<wgpu::BindGroup> {
        self.programs.get(images).cloned()
    }

    fn keep_of_program(&mut self, images: ProgramTexturesKey, binding: wgpu::BindGroup) {
        if self.programs.len() >= Self::MAX_PROGRAMS {
            self.programs.clear();
        }
        self.programs.insert(images, binding);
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

/// A mesh arena of a segment, uploaded once per flush. A run of gradients
/// that draws its triangles (`GradientRun::mesh`) binds the segment's in place
/// of a box, whose layout its vertices share; a fill of a shader binds
/// the same, or that of the textured meshes (`ShaderFillGeometry`).
struct MeshBuffers {
    vertex_buffer: wgpu::Buffer,
    index_buffer: wgpu::Buffer,
}

impl MeshBuffers {
    /// The arena of `segment` its gradients and fills draw triangles of.
    fn of_gradients(segment: &DrawSegment, ctx: &mut ReplayContext<'_>) -> Option<Self> {
        Self::upload(
            &segment.gradient_mesh_vertices,
            &segment.gradient_mesh_indices,
            ["Gradient Mesh Vertex Buffer", "Gradient Mesh Index Buffer"],
            ctx,
        )
    }

    /// The arena of the meshes whose vertices say where their image is read.
    fn textured(segment: &DrawSegment, ctx: &mut ReplayContext<'_>) -> Option<Self> {
        Self::upload(
            &segment.textured_mesh_vertices,
            &segment.textured_mesh_indices,
            ["Textured Mesh Vertex Buffer", "Textured Mesh Index Buffer"],
            ctx,
        )
    }

    /// `None` for an arena of no index.
    fn upload<V: bytemuck::Pod>(
        vertices: &[V],
        indices: &[u32],
        [vertices_named, indices_named]: [&'static str; 2],
        ctx: &mut ReplayContext<'_>,
    ) -> Option<Self> {
        if indices.is_empty() {
            return None;
        }
        let (vertex_buffer, index_buffer) = ctx
            .resources
            .buffer_pool_mut()
            .acquire_vertex_and_index_buffers_with_belt(
                ctx.device,
                ctx.encoder.untallied(),
                vertices_named,
                bytemuck::cast_slice(vertices),
                indices_named,
                bytemuck::cast_slice(indices),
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

impl GpuReplay {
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
        ctx: &mut ReplayContext<'_>,
    ) -> Option<PreparedCachedImages> {
        let ReplayContext {
            device,
            pipelines,
            resources,
            encoder,
            ..
        } = ctx.reborrow();
        if segment.cached_images.is_empty() {
            return None;
        }
        self.texture_batch.clear();

        let sdr = resources.texture_cache().sdr_range().clone();
        for draw in &segment.cached_images {
            // A draw recorded against another placement of its image binds
            // nothing: its UV rectangle names texels the entry no longer holds.
            if let Some(cached) = resources
                .texture_cache_mut()
                .get_at(&draw.key, draw.generation)
                && let Some(view) = cached.tile_view(draw.key.tile())
                && self.image_bindings.ensure_entry(
                    (&draw.key, draw.generation),
                    cached.atlas_page_generation(),
                    (&self.linear_sampler, view),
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

    fn replay_cached_images_in_pass(
        &self,
        segment: &DrawSegment,
        range: std::ops::Range<usize>,
        open: &mut OpenPass<'_, '_>,
    ) {
        let OpenPass {
            pass: render_pass,
            size,
            device,
            pipelines,
            ..
        } = open;
        enum BoundTexture<'a> {
            None,
            Atlas(PageGeneration),
            Standalone(&'a TextureKey),
        }

        let (vp_w, vp_h) = *size;
        let sources = BlendSources::of(device);
        let blend_of = |draw: &CachedImageDraw| BlendKey::of_mode(draw.mode, sources);
        let mut active_composite: Option<TextureCompositeKey> = None;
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
                    && blend_of(next) == blend_of(first)
                    && next.route == first.route
                    && next.filter.is_none()
                {
                    end += 1;
                } else {
                    break;
                }
            }

            let clamped = scissor_texels(first.scissor, (vp_w, vp_h), self.attachment_origin);
            if let Some(rect) = clamped {
                let composite = TextureCompositeKey {
                    blend: blend_of(first),
                    route: first.route,
                    samples: render_pass.samples(),
                    depth_use: render_pass.depth_use(),
                };
                if active_composite != Some(composite) {
                    render_pass.set_pipeline(pipelines.texture_composite(device, composite));
                    active_composite = Some(composite);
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
                render_pass.draw_indexed(quad::QUAD, 0, idx as u32..end as u32);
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
        ctx: &mut ReplayContext<'_>,
    ) -> crate::error::Result<()> {
        let pending_images = &segment.cached_images[range];

        if pending_images.is_empty() {
            return Ok(());
        }

        let mut active_texture_id: Option<TextureKey> = None;
        let mut active_texture: Option<(wgpu::TextureView, Option<ImageRangeBinding>)> = None;
        let mut active_route = TexelRoute::Sampled;
        let mut active_scissor: ScissorRect = None;
        let mut active_mode = BlendMode::SrcOver;
        let mut active_filter = None;

        for draw in pending_images {
            let CachedImageDraw {
                key: texture_id,
                generation,
                route,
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
                            route: active_route,
                            target,
                            texture_view,
                            range: range.as_ref(),
                            sampling: wgpu::FilterMode::Linear,
                            scissor: active_scissor,
                            bends: false,
                        },
                        active_filter,
                        clip_table_binding,
                        ctx,
                    )?;
                }
                active_texture_id = Some(texture_id.clone());
                active_route = *route;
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
                        route: active_route,
                        target,
                        texture_view,
                        range: range.as_ref(),
                        sampling: wgpu::FilterMode::Linear,
                        scissor: active_scissor,
                        bends: false,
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
                    route: active_route,
                    target,
                    texture_view,
                    range: range.as_ref(),
                    sampling: wgpu::FilterMode::Linear,
                    scissor: active_scissor,
                    bends: false,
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
        ctx: &mut ReplayContext<'_>,
    ) -> crate::error::Result<Option<wgpu::Buffer>> {
        let ReplayContext {
            device,
            pipelines,
            resources,
            encoder,
            replay_resources,
            ..
        } = ctx.reborrow();
        let draws = &segment.external_images;
        if draws.is_empty() {
            return Ok(None);
        }

        self.external_bindings
            .retain(|_, captured| captured.allocation.is_alive());

        // Pass 1: enroll every external image in the current submission epoch
        // before mutating `self.texture_batch`, so any early `?` error never
        // leaves stale instances in the shared batch.
        self.beneath_bindings.clear();
        for image in draws {
            if let Some(shown) = ShownTexture::of(&image.texture) {
                let place = self.place_of_binding(shown);
                let Err(place) = place else {
                    continue;
                };
                let graph = replay_resources.frame_graph();
                let made = match shown {
                    ShownTexture::Backdrop { run, .. } => graph.filtered_backdrop(run),
                    ShownTexture::Layer(layer) => graph.shown_layer(layer),
                };
                let Some((target, holds)) = made else {
                    continue;
                };
                // A blur that ends the chain leaves its last doubling to this read.
                let is_bent = matches!(shown, ShownTexture::Backdrop { bent: true, .. });
                let sampler = if is_bent || holds.is_reduced() {
                    &self.linear_sampler
                } else {
                    &self.nearest_sampler
                };
                resources.reserve_prepared(PreparedCost::objects(1))?;
                encoder.count_bind_group_creations(1);
                self.beneath_bindings.insert(
                    place,
                    BeneathBinding {
                        shown,
                        holds,
                        binding: texture_bind_group(
                            device,
                            &pipelines.texture_bind_group_layout,
                            "Beneath Segment Binding",
                            (sampler, &target.view),
                            resources.texture_cache().sdr_range(),
                        ),
                    },
                );
                continue;
            }
            let ExternalSource::Application(lease, sampling) = &image.texture else {
                continue;
            };
            let epoch = resources.prepared_epoch();
            let key = (lease.allocation_key(), *sampling);
            let needs_insert = !self
                .external_bindings
                .get(&key)
                .is_some_and(|captured| captured.allocation.matches(lease));
            if needs_insert {
                resources.retain_external_lease(lease.clone())?;
                let charge = resources.reserve_external_binding(PreparedCost::objects(1))?;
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
                            layout: &pipelines.yuv_planes_bind_group_layout,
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
                    let charge = resources.reserve_external_binding(PreparedCost::objects(1))?;
                    captured.charge = Some(charge);
                    captured.last_enrolled_epoch = epoch;
                }
            }
        }

        // Pass 2: all enrollments succeeded; pack instances into one vertex buffer.
        self.texture_batch.clear();
        for image in draws {
            let mut instance = image.instance;
            let beneath =
                ShownTexture::of(&image.texture).and_then(|shown| self.beneath_binding(shown));
            if let ExternalSource::Backdrop(ShownBackdrop { output, .. })
            | ExternalSource::Layer(_, output) = &image.texture
                && let Some(beneath) = beneath
            {
                instance.src_uv = beneath.holds.uv(*output);
                if let ExternalSource::Backdrop(shown) = &image.texture
                    && let Some(reads) = shown.reads
                {
                    instance.near = beneath.holds.middles_of(reads);
                }
            }
            let _ = self.texture_batch.add(instance);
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

    /// The binding of `shown`, `None` where the chain of a backdrop failed closed: its panes show
    /// nothing.
    fn beneath_binding(&self, shown: ShownTexture) -> Option<&BeneathBinding> {
        let place = self.place_of_binding(shown).ok()?;
        Some(&self.beneath_bindings[place])
    }

    /// Where the binding of `shown` stands, or is to, among those of the segment, which are in order.
    fn place_of_binding(&self, shown: ShownTexture) -> Result<usize, usize> {
        self.beneath_bindings
            .binary_search_by_key(&shown, |beneath| beneath.shown)
    }

    fn replay_external_images_in_pass(
        &self,
        segment: &DrawSegment,
        range: std::ops::Range<usize>,
        open: &mut OpenPass<'_, '_>,
    ) {
        let OpenPass {
            pass: render_pass,
            size,
            device,
            pipelines,
            ..
        } = open;
        // How the texels are read, and through what.
        let read_through = |texture: &ExternalSource| match texture {
            ExternalSource::Application(lease, sampling) => {
                let key = (lease.allocation_key(), *sampling);
                let captured = self.external_bindings.get(&key);
                let captured = captured.expect("BUG: external binding was inserted");
                let shader = match lease.chroma() {
                    None => QuadShader::Texels(lease.descriptor().alpha.route()),
                    Some(_) => QuadShader::Yuv,
                };
                Some((shader, &captured.binding))
            }
            ExternalSource::Backdrop(_) | ExternalSource::Layer(..) => ShownTexture::of(texture)
                .and_then(|shown| self.beneath_binding(shown))
                .map(|beneath| {
                    let shader = match beneath.shown {
                        ShownTexture::Backdrop { bent: true, .. } => QuadShader::Lens,
                        _ => QuadShader::Texels(TexelRoute::Sampled),
                    };
                    (shader, &beneath.binding)
                }),
        };
        let (vp_w, vp_h) = *size;
        let mut active_shader = None;
        let mut active_binding: Option<&wgpu::BindGroup> = None;
        let mut active_scissor: Option<TexelRect> = None;

        let mut idx = range.start;
        while idx < range.end {
            let ExternalImage {
                texture, scissor, ..
            } = &segment.external_images[idx];
            let read = read_through(texture);

            let mut end = idx + 1;
            while end < range.end {
                let next = &segment.external_images[end];
                if read_through(&next.texture) == read && next.scissor == *scissor {
                    end += 1;
                } else {
                    break;
                }
            }

            let clamped = scissor_texels(*scissor, (vp_w, vp_h), self.attachment_origin);
            if let (Some(rect), Some((shader, binding))) = (clamped, read) {
                if active_shader != Some(shader) {
                    let (samples, depth_use) = (render_pass.samples(), render_pass.depth_use());
                    render_pass.set_pipeline(match shader {
                        QuadShader::Texels(route) => pipelines.texture_composite(
                            device,
                            TextureCompositeKey {
                                blend: BlendKey::Fixed(BlendMode::SrcOver),
                                route,
                                samples,
                                depth_use,
                            },
                        ),
                        QuadShader::Yuv => pipelines.external_yuv(device, samples, depth_use),
                        QuadShader::Lens => pipelines.lens(device, samples, depth_use),
                    });
                    active_shader = Some(shader);
                }
                if active_binding != Some(binding) {
                    render_pass.set_bind_group(1, binding, &[]);
                    active_binding = Some(binding);
                }
                if active_scissor != Some(rect) {
                    render_pass.set_scissor(rect);
                    active_scissor = Some(rect);
                }
                render_pass.draw_indexed(quad::QUAD, 0, idx as u32..end as u32);
            }
            idx = end;
        }
    }

    pub(crate) fn flush_texture_batch_premultiplied_with_mode_and_clip(
        &mut self,
        draw: TextureBatchDraw<'_>,
        clip_table_binding: Option<&DynamicUniformBinding>,
        ctx: &mut ReplayContext<'_>,
    ) -> crate::error::Result<()> {
        self.flush_texture_batch_with_filter_binding(draw, None, clip_table_binding, ctx)
    }

    fn flush_cached_texture_batch(
        &mut self,
        draw: TextureBatchDraw<'_>,
        filter: Option<crate::record::image_source::ImageSourceFilter>,
        clip_table_binding: &DynamicUniformBinding,
        ctx: &mut ReplayContext<'_>,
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
        )
    }

    fn flush_texture_batch_with_filter_binding(
        &mut self,
        draw: TextureBatchDraw<'_>,
        filter_binding: Option<&wgpu::BindGroup>,
        clip_table_binding: Option<&DynamicUniformBinding>,
        ctx: &mut ReplayContext<'_>,
    ) -> crate::error::Result<()> {
        let TextureBatchDraw {
            route,
            mode,
            target,
            texture_view,
            range,
            sampling,
            scissor,
            bends,
        } = draw;
        let ReplayContext {
            viewport_size,
            device,
            pipelines,
            resources,
            encoder,
            ..
        } = ctx.reborrow();
        if self.texture_batch.is_empty() {
            return Ok(());
        }
        if let Err(refused) = resources.reserve_prepared(PreparedCost::objects(1)) {
            self.texture_batch.clear();
            return Err(refused);
        }

        #[cfg(debug_assertions)]
        tracing::trace!(
            ?mode,
            "GpuReplay::flush_texture_batch_premultiplied_with_mode: {} instances",
            self.texture_batch.len()
        );

        let blend = BlendKey::of_mode(mode, BlendSources::of(device));
        let composite = TextureCompositeKey {
            blend,
            route,
            samples: crate::device::samples::Samples::One,
            depth_use: crate::device::samples::DepthUse::Absent,
        };

        let sampler = match sampling {
            wgpu::FilterMode::Nearest => &self.nearest_sampler,
            wgpu::FilterMode::Linear => &self.linear_sampler,
        };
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
        let pipeline = if bends {
            pipelines.lens(device, composite.samples, composite.depth_use)
        } else if filter_binding.is_some() {
            pipelines.filtered_texture_composite(device, blend, route)
        } else {
            pipelines.texture_composite(device, composite)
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
        self.quads.bind(&mut render_pass);
        render_pass.set_vertex_buffer(1, instance_buffer.slice(..));

        if set_clamped_scissor(
            &mut render_pass,
            scissor,
            viewport_size,
            self.attachment_origin,
        ) {
            render_pass.draw_indexed(quad::QUAD, 0, 0..self.texture_batch.len() as u32);
        }
        drop(render_pass);
        self.texture_batch.clear();
        Ok(())
    }
}

mod batch_clips;
mod clip_stretch;
mod coverage;
pub(super) mod early_z;
pub(crate) mod ordered;
mod path_meshes;
mod run_clip;
pub(super) mod shader_fills;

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
        let source = crate::device::pipeline_device::PipelineSource::default();
        let layout = source.ahead(&device).bind_group_layout(
            "Image Cache Test Layout",
            &[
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
        );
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
