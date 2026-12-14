//! Segment-flush, dispatch-loop, and GPU-plumbing component for `FramePainter`.
//!
//! `GpuReplay` owns the five static GPU plumbing fields shared by every flush
//! method, the per-frame texture-instance scratch batch, all six segment
//! flushers that submit recorded `DrawSegment` IR to the GPU, the top-level
//! `submit` dispatch loop, and opacity-layer recursion. Record and replay
//! ownership stay separate: the IR crosses between them and nothing else.
//!
//! ## Recorded order invariant
//!
//! Each sealed segment replays its typed ranges in insertion order. Contiguous
//! geometry runs share a render pass; textures and destination reads remain barriers.
//! Uploading arenas once does not regroup or reorder their recorded ranges.
//!
//! ## Viewport bind-group layout
//!
//! `viewport_bind_group` is created in `GpuReplay::new` against
//! `pipelines.viewport_bind_group_layout()`, the layout every pipeline of
//! that `PipelineSet` was built against. A bind group binds under any
//! pipeline whose layout at its index is group-equivalent (the same entries),
//! so it also binds under the sets the painter builds for other target
//! formats; a layout with other entries is a validation error. See the
//! `pipelines/set.rs` module doc.
//!
//! ## No `Matrix4` in this module
//!
//! This module is `Matrix4`-free (same rule as
//! `record/batches/`).  Transforms live in `GpuStateStack` (glam internally) and cross
//! the record/replay boundary as baked float arrays in the `DrawSegment` IR.

use std::sync::Arc;

use wgpu::util::DeviceExt;

use crate::error::Result;

use crate::{
    frame::RenderTarget,
    pipelines::set::PipelineSet,
    pixel_space::AttachmentOrigin,
    record::command_ir::{DrawItem, DrawSegment},
    record::instancing::{InstanceBatch, TextureInstance},
    resources::GpuResources,
    resources::glyph_atlas::TextAtlas,
};

/// Disjoint per-frame GPU borrows passed through 2D and 3D replay stages
/// without heap allocation.
pub(crate) struct ReplayContext<'a> {
    pub viewport_size: (u32, u32),
    pub surface_format: wgpu::TextureFormat,
    pub device: &'a Arc<wgpu::Device>,
    pub queue: &'a Arc<wgpu::Queue>,
    pub pipelines: &'a mut PipelineSet,
    pub resources: &'a mut GpuResources,
    pub encoder: &'a mut crate::frame::encoder::FrameEncoder,
}

struct CapturedExternalBinding {
    // Strong identity prevents allocation-pointer ABA while the cache lives.
    _lease: crate::resources::external_textures::ExternalAllocationLease,
    binding: wgpu::BindGroup,
    charge: Arc<crate::device::domain::PreparedPermit>,
    last_enrolled_epoch: Option<u64>,
}

struct UnclippedBinding {
    size: (u32, u32),
    origin: AttachmentOrigin,
    binding: wgpu::BindGroup,
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct ClipBindingKey {
    // Strong clip identity prevents allocation-pointer ABA during replay.
    clip: crate::record::clip_chain::ClipChain,
    mapping: [u64; 6],
    attachment_size: (u32, u32),
    uniform_size: (u32, u32),
    origin: AttachmentOrigin,
}

/// Owns the five GPU plumbing fields, the per-frame texture-instance scratch
/// batch, all segment-flush methods, the top-level `submit` dispatch loop,
/// and opacity-layer recursion.
///
/// Created once per `FramePainter` via `GpuReplay::new` and stored as the
/// `replay` field.  The painter retains `device`, `queue`, `pipelines`,
/// `resources`, `surface_format`, and `size`; those are passed as borrowed
/// parameters so that `&mut GpuReplay` and the painter's own fields can
/// coexist in the same call without an `&mut self` on the painter.
// `wgpu::Device` / `wgpu::Queue` / `wgpu::Buffer` / `wgpu::BindGroup` /
// `wgpu::Sampler` are opaque GPU handles with no useful `Debug` impl.
pub(super) struct DepthAttachment {
    pub(super) _texture: wgpu::Texture,
    pub(super) view: wgpu::TextureView,
}

pub(super) struct GpuReplay {
    // ── Static GPU plumbing moved from FramePainter ───────────────────────────
    /// Viewport uniform buffer (updated on resize, read by all instanced
    /// and gradient pipelines as group 0 binding 0).

    /// Viewport bind group (group 0 for all instanced / gradient / shadow
    /// pipelines).
    ///
    /// Created against `PipelineSet::viewport_bind_group_layout`, so it binds
    /// under every pipeline whose group 0 layout has the same entries.
    pub(super) uniform_size: (u32, u32),
    /// Signed root-space pixel corresponding to attachment pixel (0, 0).
    pub(super) attachment_origin: AttachmentOrigin,
    pub(super) filter_attachment_depth: usize,
    pub(super) viewport_bind_group: wgpu::BindGroup,
    dummy_mask_view: wgpu::TextureView,
    /// Single static `[0_i32; 4]` uniform buffer shared by every unclipped
    /// target binding so offscreen/main toggles allocate no consumer buffer.
    disabled_clip_buffer: wgpu::Buffer,
    // Bounded LRU of unclipped target bindings keyed by `(uniform_size, attachment_origin)`;
    // cache hits allocate zero GPU bytes and zero GPU objects.
    unclipped_bindings: smallvec::SmallVec<[UnclippedBinding; 8]>,
    /// Static bind group with all-unclipped `ClipTable` (`clip_table[0] = GpuClipEntry::NONE`).
    pub(super) identity_clip_table_bind_group: wgpu::BindGroup,
    /// Lazily created static bind group for unclipped tessellated draws (`ResolvedClip::NONE`).
    pub(super) identity_tess_clip_bind_group: Option<wgpu::BindGroup>,
    /// Reusable pool of gradient-stop textures + bind groups (one distinct slot
    /// per gradient-bearing segment within a frame, rewound at `finish_external_frame`).
    gradient_stop_pool: Vec<(u32, wgpu::Texture, wgpu::BindGroup)>,
    gradient_stop_cursor: usize,
    gradient_stop_scratch: Vec<u8>,
    /// 2-slot LRU cache of `Depth32Float` attachments for Painter's-Order
    /// Early-Z passes (`StoreOp::Discard` keeps it tile-local on TBDR GPUs),
    /// avoiding per-frame reallocation when alternating between main surface
    /// and an offscreen layer of a different size.
    pub(super) depth_textures:
        crate::resources::small_lru::SmallLru<(u32, u32), DepthAttachment, 2>,
    /// Reusable scratch buffers for Painter's-Order Z-Buffer compact instances.
    pub(super) z_opaque_rects: Vec<crate::record::instancing::CompactOpaqueRectInstance>,
    pub(super) z_rounded_rects: Vec<crate::record::instancing::CompactRoundedRectInstance>,
    pub(super) z_circles: Vec<crate::record::instancing::CompactCircleInstance>,
    pub(super) z_glyphs: Vec<crate::record::instancing::CompactGlyphInstance>,
    pub(super) z_linear_gradients: Vec<crate::record::effects::LinearGradientInstance>,
    pub(super) z_shadows: Vec<crate::record::instancing::ShadowInstance>,
    /// The family and device bounds of each translucent run an early-Z pass
    /// admitted, which each later run of another family is tested against.
    pub(super) z_run_bounds: Vec<(u8, [f32; 4])>,
    /// Intrusive spatial-grid link list `(run_index, next_link)` reused by
    /// `early_z::BatchOrder` so overlap checks stay `O(N)` with zero warm
    /// allocations.
    pub(super) z_run_links: Vec<(u16, u16)>,
    // Every cached mask is produced earlier in the same submit encoder. One
    // clip can hold masks over different crops, and crops its interior holds
    // whole; a request reuses any whose crop contains its own and answers it
    // (`clip::CropBinding::answers`).
    clip_bindings: rustc_hash::FxHashMap<ClipBindingKey, Vec<(clip::MaskCrop, clip::CropBinding)>>,
    /// Reusable scratch tape for `ClipChain::lower_into`.
    pub(super) clip_tape: crate::record::clip_chain::ClipTape,
    /// Reusable scratch vector of per-run clip bind groups inside `flush_segment`.
    pub(super) segment_clip_bindings: Vec<wgpu::BindGroup>,
    /// Reusable scratch map of distinct `(ClipChain, scissor_covers_clip)` footprints inside `flush_segment`.
    pub(super) segment_clip_uses: rustc_hash::FxHashMap<
        (crate::record::clip_chain::ClipChain, bool),
        flush::ordered::ClipUse,
    >,
    /// Last seen `TextureCache::bind_group_epoch()` for cached image bind groups.
    pub(super) cached_image_bind_group_epoch: u64,
    /// Cached shared atlas `wgpu::BindGroup`s per atlas page reused across steady frames.
    pub(super) cached_atlas_bind_groups: Vec<Option<wgpu::BindGroup>>,
    /// Cached standalone image `wgpu::BindGroup`s reused across steady frames.
    pub(super) cached_standalone_bind_groups: rustc_hash::FxHashMap<
        crate::resources::texture_cache::TextureKey,
        flush::CachedImageBinding,
    >,
    /// Pooled `R8Unorm` clip coverage textures kept alive until `finish_external_frame`
    /// so no subsequent clip mask in the same frame can overwrite them.
    frame_clip_masks: Vec<crate::resources::texture_pool::PooledTexture>,
    clip_mask_pipeline: Option<crate::replay::clip_mask::ClipMaskPipeline>,

    /// Shared unit-quad vertex buffer (0,0 to 1,1) reused by all instanced
    /// pipelines.
    unit_quad_buffer: wgpu::Buffer,

    /// Shared unit-quad index buffer (two triangles: 0,1,2 and 0,2,3).
    unit_quad_index_buffer: wgpu::Buffer,

    /// Default texture sampler (linear filtering, clamp-to-edge).
    ///
    /// `pub(super)` so the sibling `ssaa` module's `impl GpuReplay` block can
    /// reuse this sampler for the box-downsample bind group without adding a
    /// second sampler field.  The `wgpu` module boundary is `super` here.
    pub(super) default_sampler: wgpu::Sampler,
    nearest_sampler: wgpu::Sampler,
    external_linear_sampler: wgpu::Sampler,
    // Frame-local strong leases prevent pointer reuse while bindings are cached.
    external_bindings: rustc_hash::FxHashMap<
        (usize, crate::resources::external_textures::ExternalSampling),
        CapturedExternalBinding,
    >,

    // ── Per-frame texture-instance scratch batch ─────────────────────────────
    /// Per-frame scratch batch for texture instances.
    ///
    /// Allocated once at construction time (1 024-instance capacity) and
    /// cleared after each flush.  Accumulate with `.texture_batch.add(instance)`;
    /// submit with one of the `flush_texture_batch*` methods.
    pub(super) texture_batch: InstanceBatch<TextureInstance>,
    /// The glyph atlas' bind group for the submit in progress, taken at
    /// the top of [`Self::submit`] so every `flush_segment` — including
    /// the ones an offscreen or SSAA path reaches — samples the same pages.
    pub(super) glyph_bind_group: Option<wgpu::BindGroup>,
}

// `submit` and all flush methods accept `device`, `queue`, `pipelines`,
// `resources`, and `viewport_size` as borrowed parameters because those live
// on `FramePainter`.  The painter retains `size` for record-side methods that
// also need it; passing it explicitly keeps the borrow-seam clean.
//
// `cast_possible_truncation`, `cast_sign_loss`, and `cast_possible_wrap` are
// suppressed for the same reason as in `painter.rs`: GPU rendering converts
// between numeric types (pixel coords, buffer indices, instance counts)
// intentionally.
impl GpuReplay {
    /// Construct a new [`GpuReplay`] with all five GPU plumbing fields initialised.
    ///
    /// `pipelines` must already be constructed (it owns the
    /// `viewport_bind_group_layout`); the bind group created here is built
    /// against that layout and binds under every set whose layout has its
    /// entries.
    ///
    /// Mirrors the viewport-buffer / bind-group / unit-quad / sampler
    /// construction a painter built over a shared device needs.
    pub(super) fn new(
        device: &wgpu::Device,
        pipelines: &PipelineSet,
        initial_width: u32,
        initial_height: u32,
    ) -> Self {
        // ── Viewport uniform buffer ───────────────────────────────────────────
        // [width, height, padding, padding] — matches the shader uniform layout.
        let viewport_data = [
            initial_width as f32,
            initial_height as f32,
            0.0_f32,
            0.0_f32,
        ];
        let viewport_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Viewport Uniform Buffer"),
            contents: bytemuck::cast_slice(&viewport_data),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });

        // ── Viewport bind group ───────────────────────────────────────────────
        // Must be built against the layout from `PipelineSet` — see module doc.
        let dummy_mask_view = device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("Disabled clip placeholder"),
                size: wgpu::Extent3d {
                    width: 1,
                    height: 1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::R8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
            .create_view(&wgpu::TextureViewDescriptor::default());
        let disabled_clip_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Disabled clip consumer"),
            contents: bytemuck::cast_slice(&[0_i32; 4]),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let viewport_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Viewport Bind Group"),
            layout: pipelines.viewport_bind_group_layout(),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: viewport_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&dummy_mask_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: disabled_clip_buffer.as_entire_binding(),
                },
            ],
        });

        // ── Shared unit quad geometry ─────────────────────────────────────────
        #[rustfmt::skip]
        let unit_quad_vertices: &[f32] = &[
            0.0, 0.0,  // Top-left
            1.0, 0.0,  // Top-right
            1.0, 1.0,  // Bottom-right
            0.0, 1.0,  // Bottom-left
        ];
        let unit_quad_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Unit Quad Vertex Buffer"),
            contents: bytemuck::cast_slice(unit_quad_vertices),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let unit_quad_indices: &[u16] = &[
            0, 1, 2, // Triangle 1
            0, 2, 3, // Triangle 2
        ];
        let unit_quad_index_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Unit Quad Index Buffer"),
            contents: bytemuck::cast_slice(unit_quad_indices),
            usage: wgpu::BufferUsages::INDEX,
        });

        // ── Default texture sampler ───────────────────────────────────────────
        let default_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("Default Texture Sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            lod_min_clamp: 0.0,
            lod_max_clamp: 100.0,
            compare: None,
            anisotropy_clamp: 1,
            border_color: None,
        });

        let identity_clip_entries = [crate::record::clip_table::GpuClipEntry::NONE;
            crate::record::clip_table::MAX_SEGMENT_CLIPS];
        let identity_clip_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Identity Segment Clip Table Buffer"),
            contents: bytemuck::cast_slice(&identity_clip_entries),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let identity_clip_table_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Identity Segment Clip Table Bind Group"),
            layout: &pipelines.clip_table_bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: identity_clip_buffer.as_entire_binding(),
            }],
        });

        Self {
            viewport_bind_group,
            dummy_mask_view,
            disabled_clip_buffer,
            unclipped_bindings: smallvec::SmallVec::new(),
            identity_clip_table_bind_group,
            identity_tess_clip_bind_group: None,
            gradient_stop_pool: Vec::new(),
            gradient_stop_cursor: 0,
            gradient_stop_scratch: Vec::new(),
            depth_textures: crate::resources::small_lru::SmallLru::new(),
            z_opaque_rects: Vec::new(),
            z_rounded_rects: Vec::new(),
            z_circles: Vec::new(),
            z_glyphs: Vec::new(),
            z_linear_gradients: Vec::new(),
            z_shadows: Vec::new(),
            z_run_bounds: Vec::new(),
            z_run_links: Vec::new(),
            clip_bindings: rustc_hash::FxHashMap::default(),
            clip_tape: crate::record::clip_chain::ClipTape::default(),
            segment_clip_bindings: Vec::new(),
            segment_clip_uses: rustc_hash::FxHashMap::default(),
            cached_image_bind_group_epoch: u64::MAX,
            cached_atlas_bind_groups: Vec::new(),
            cached_standalone_bind_groups: rustc_hash::FxHashMap::default(),
            frame_clip_masks: Vec::new(),
            clip_mask_pipeline: None,
            uniform_size: (initial_width, initial_height),
            attachment_origin: AttachmentOrigin::ROOT,
            filter_attachment_depth: 0,
            unit_quad_buffer,
            unit_quad_index_buffer,
            default_sampler,
            nearest_sampler: device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("Nearest Sampler"),
                mag_filter: wgpu::FilterMode::Nearest,
                min_filter: wgpu::FilterMode::Nearest,
                mipmap_filter: wgpu::MipmapFilterMode::Nearest,
                lod_max_clamp: 0.0,
                ..Default::default()
            }),
            external_linear_sampler: device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("External Linear Mip-zero Sampler"),
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                mipmap_filter: wgpu::MipmapFilterMode::Nearest,
                lod_max_clamp: 0.0,
                ..Default::default()
            }),
            external_bindings: rustc_hash::FxHashMap::default(),
            texture_batch: InstanceBatch::new(1024),
            glyph_bind_group: None,
        }
    }

    /// Holds `mask` as a clip mask of the frame, as a frame that unwound
    /// before it finished leaves it.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn hold_clip_mask(&mut self, mask: crate::resources::texture_pool::PooledTexture) {
        self.frame_clip_masks.push(mask);
    }

    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn reserve_scratch_for_test(&mut self) {
        self.z_opaque_rects.reserve(64);
        self.gradient_stop_scratch.reserve(32);
    }

    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn retained_scratch_capacity(&self) -> usize {
        self.z_opaque_rects.capacity()
            + self.z_rounded_rects.capacity()
            + self.z_circles.capacity()
            + self.z_glyphs.capacity()
            + self.z_linear_gradients.capacity()
            + self.z_shadows.capacity()
            + self.z_run_bounds.capacity()
            + self.gradient_stop_scratch.capacity()
            + self.clip_bindings.capacity()
            + self.segment_clip_bindings.capacity()
            + self.segment_clip_uses.capacity()
            + self.external_bindings.capacity()
    }

    pub(crate) fn reclaim(
        &mut self,
        level: flui_foundation::memory::MemoryPressureLevel,
        pool: &mut crate::resources::texture_pool::TexturePool,
    ) {
        for mask in self.frame_clip_masks.drain(..) {
            pool.release(mask);
        }
        self.cached_standalone_bind_groups.clear();
        self.external_bindings.clear();
        self.clip_bindings.clear();
        self.segment_clip_bindings.clear();
        self.segment_clip_uses.clear();
        if level == flui_foundation::memory::MemoryPressureLevel::Critical {
            self.glyph_bind_group = None;
            self.cached_standalone_bind_groups.shrink_to_fit();
            self.cached_atlas_bind_groups.clear();
            self.cached_atlas_bind_groups.shrink_to_fit();
            self.external_bindings.shrink_to_fit();
            self.clip_bindings.shrink_to_fit();
            self.segment_clip_bindings.shrink_to_fit();
            self.segment_clip_uses.shrink_to_fit();
            self.depth_textures.clear();
            self.gradient_stop_pool.clear();
            self.gradient_stop_pool.shrink_to_fit();
            self.gradient_stop_cursor = 0;
            self.gradient_stop_scratch.clear();
            self.gradient_stop_scratch.shrink_to_fit();
            self.z_opaque_rects.clear();
            self.z_opaque_rects.shrink_to_fit();
            self.z_rounded_rects.clear();
            self.z_rounded_rects.shrink_to_fit();
            self.z_circles.clear();
            self.z_circles.shrink_to_fit();
            self.z_glyphs.clear();
            self.z_glyphs.shrink_to_fit();
            self.z_linear_gradients.clear();
            self.z_linear_gradients.shrink_to_fit();
            self.z_shadows.clear();
            self.z_shadows.shrink_to_fit();
            self.z_run_bounds.clear();
            self.z_run_bounds.shrink_to_fit();
            self.z_run_links.clear();
            self.z_run_links.shrink_to_fit();
            self.frame_clip_masks.shrink_to_fit();
            self.unclipped_bindings.clear();
            self.unclipped_bindings.shrink_to_fit();
            self.identity_tess_clip_bind_group = None;
        }
    }

    pub(super) fn finish_external_frame(
        &mut self,
        pool: &mut crate::resources::texture_pool::TexturePool,
    ) {
        const MAX_RETAINED_GRADIENT_STOPS: usize = 16;
        // Release the cloned glyph atlas bind group so a subsequent atlas grow
        // or Critical reset drops the old GPU pages immediately.
        self.glyph_bind_group = None;
        self.external_bindings.clear();
        self.clip_bindings.clear();
        for mask in self.frame_clip_masks.drain(..) {
            pool.release(mask);
        }
        self.gradient_stop_cursor = 0;
        if self.gradient_stop_pool.len() > MAX_RETAINED_GRADIENT_STOPS {
            self.gradient_stop_pool
                .truncate(MAX_RETAINED_GRADIENT_STOPS);
        }
    }

    /// Update CPU target state; bindings already encoded remain immutable.
    pub(super) fn update_viewport(&mut self, width: u32, height: u32) {
        self.uniform_size = (width, height);
        self.attachment_origin = AttachmentOrigin::ROOT;
        self.filter_attachment_depth = 0;
    }

    /// Extra destination-read storage inside a foreground attachment is admitted
    /// with the same completion-owned permits as its source and filter passes.
    pub(crate) fn admit_filter_composite(
        &self,
        size: (u32, u32),
        format: wgpu::TextureFormat,
        resources: &mut GpuResources,
    ) -> Result<()> {
        if self.filter_attachment_depth == 0 {
            return Ok(());
        }
        resources.admit_foreground_target(size, format, 1)?;
        resources.reserve_prepared(crate::device::domain::PreparedCost {
            gpu_bytes: 128,
            cpu_bytes: 128,
            objects: 6,
        })
    }

    /// Freeze group zero before any kind of composite, including offscreen-only work.
    pub(super) fn prepare_viewport_binding(
        &mut self,
        device: &Arc<wgpu::Device>,
        pipelines: &PipelineSet,
        resources: &mut GpuResources,
    ) -> Result<()> {
        self.viewport_bind_group = self.prepare_unclipped_binding(device, pipelines, resources)?;
        Ok(())
    }

    // =========================================================================
    // Top-level dispatch loop
    // =========================================================================

    /// Consume the drained draw-item list and submit all recorded GPU work to
    /// the encoder.
    ///
    /// ## Dispatch order — load-bearing
    ///
    /// Items are processed in the order they were drained from `draw_order`:
    ///
    /// - `DrawItem::Segment`          → `flush_segment` (recorded range order)
    /// - `DrawItem::Backdrop`         → ordered attachment read and filter
    /// - `DrawItem::OpacityLayer`     → `flush_opacity_layer` (recursive)
    ///
    /// Text is a batch of its segment (`glyph_batch`), so it renders wherever
    /// the segment does — in draw order, into a layer's offscreen, inside an
    /// advanced-shape or SSAA tile — with no separate pass.
    ///
    /// ## R2 — `texture_batch` drain invariant
    ///
    /// `texture_batch` is a single scratch buffer shared across the dispatch
    /// loop and all `flush_opacity_layer` recursion.  Every `flush_texture_batch*`
    /// call drains and clears it before returning, so depth-N+1 content cannot
    /// leak into depth-N.  `&mut self` serializes the recursion.
    #[expect(
        clippy::too_many_arguments,
        reason = "device, queue, pipelines, resources, glyph atlas and encoder are independent borrows of the frame's state that the caller holds as separate locals"
    )]
    pub(super) fn submit(
        &mut self,
        items: &mut Vec<DrawItem>,
        segment_pool: &mut crate::record::batches::SegmentPool,
        viewport_size: (u32, u32),
        surface_format: wgpu::TextureFormat,
        device: &Arc<wgpu::Device>,
        queue: &Arc<wgpu::Queue>,
        pipelines: &mut PipelineSet,
        resources: &mut GpuResources,
        glyphs: &TextAtlas,
        encoder: &mut crate::frame::encoder::FrameEncoder,
        target: RenderTarget<'_>,
        mut initial_load: wgpu::LoadOp<wgpu::Color>,
    ) -> Result<()> {
        self.clip_bindings.clear();
        resources
            .texture_cache_mut()
            .encode_pending_mipmaps(encoder);
        self.prepare_viewport_binding(device, pipelines, resources)?;
        // Recording is complete, so the atlas' pages are final for this
        // submit; every segment flushed below binds them.
        self.glyph_bind_group = Some(glyphs.bind_group().clone());
        // Declare every offscreen stage of the frame on one render graph and
        // bind its aliased transients before any of them is encoded
        // (ADR-0429). They go back to the pool below, on every exit.
        resources
            .lower_frame(
                items,
                crate::graph::frame::FrameAttachment {
                    origin: self.attachment_origin,
                    size: viewport_size,
                    backing: crate::painter::backdrop_backing(target, surface_format)
                        .ok()
                        .map(|texture| (texture.width(), texture.height())),
                },
                surface_format,
                device.limits().max_texture_dimension_2d,
            )
            .expect(
                "BUG: the frame lowering declares passes that read only earlier passes' textures",
            );
        // Top-level 3D scenes are prepared now and recorded on the encode
        // worker while the walk below records the rest (ADR-0432).
        let mut ahead = crate::scene3d::ScenesAhead::default();
        let prepared_ahead = self.prepare_scenes_ahead(
            items,
            segment_pool,
            &mut ReplayContext {
                viewport_size,
                surface_format,
                device,
                queue,
                pipelines,
                resources,
                encoder,
            },
            &mut ahead,
        );
        if let Err(error) = prepared_ahead {
            resources.release_frame_graph();
            crate::scene3d::join_scenes_ahead(ahead, encoder, resources);
            return Err(error);
        }
        // Fold an initial clear into the first `Segment` pass unless a
        // non-segment item runs first or the frame has no items.
        if matches!(initial_load, wgpu::LoadOp::Clear(_))
            && !matches!(items.first(), Some(DrawItem::Segment(_)))
        {
            let _clear = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("FLUI Initial Clear Pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target.view,
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load: initial_load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            initial_load = wgpu::LoadOp::Load;
        }
        // Item insertion order determines compositing order, independently of match arm order.
        let loop_res = (|| -> Result<()> {
            for (index, item) in items.drain(..).enumerate() {
                match item {
                    DrawItem::Backdrop(op) => self.replay_backdrop(
                        &op,
                        viewport_size,
                        surface_format,
                        device,
                        queue,
                        pipelines,
                        resources,
                        encoder,
                        target,
                    )?,
                    DrawItem::Segment(seg) => {
                        let seg_load = std::mem::replace(&mut initial_load, wgpu::LoadOp::Load);
                        self.flush_segment(
                            &seg,
                            viewport_size,
                            device,
                            queue,
                            pipelines,
                            resources,
                            encoder,
                            target,
                            seg_load,
                        )?;
                        segment_pool.park_segment(seg.into_boxed());
                    }
                    DrawItem::OpacityLayer(layer) => {
                        self.flush_opacity_layer(
                            layer,
                            viewport_size,
                            surface_format,
                            device,
                            queue,
                            pipelines,
                            resources,
                            encoder,
                            target,
                            Some(segment_pool),
                        )?;
                    }
                    DrawItem::AdvancedShape(op) => {
                        if let Some(surface_texture) = target.texture {
                            self.flush_advanced_shape(
                                &op,
                                surface_texture,
                                target.view,
                                viewport_size,
                                surface_format,
                                device,
                                queue,
                                pipelines,
                                resources,
                                encoder,
                            )?;
                            tracing::trace!(
                                mode = ?op.mode,
                                bounds = ?op.device_bounds,
                                "GpuReplay: advanced shape blended onto surface"
                            );
                        } else {
                            tracing::warn!(
                                mode = ?op.mode,
                                "Advanced shape blend reached a view_only target; \
                                 falling back to SrcOver (caller must pass sampleable target)"
                            );
                            self.flush_segment(
                                &op.segment,
                                viewport_size,
                                device,
                                queue,
                                pipelines,
                                resources,
                                encoder,
                                target,
                                wgpu::LoadOp::Load,
                            )?;
                        }
                        segment_pool.park_segment(op.segment.into_boxed());
                    }
                    DrawItem::SsaaPath(op) => {
                        self.render_ssaa_path(
                            &op,
                            viewport_size,
                            surface_format,
                            device,
                            queue,
                            pipelines,
                            resources,
                            encoder,
                            target.view,
                            target.texture,
                        )?;
                        tracing::trace!(
                            mode = ?op.blend,
                            bounds = ?op.device_bounds,
                            "GpuReplay: SSAA path tile composited"
                        );
                        segment_pool.park_ssaa_buffers(op.vertices, op.indices);
                    }
                    DrawItem::PathShadow(op) => {
                        let mut ctx = ReplayContext {
                            viewport_size,
                            surface_format,
                            device,
                            queue,
                            pipelines,
                            resources,
                            encoder,
                        };
                        self.render_path_shadow(&op, &mut ctx, target)?;
                        segment_pool.park_ssaa_buffers(op.vertices, op.indices);
                    }
                    DrawItem::ShaderFill(op) => {
                        let _ = std::mem::replace(&mut initial_load, wgpu::LoadOp::Load);
                        let mut ctx = ReplayContext {
                            viewport_size,
                            surface_format,
                            device,
                            queue,
                            pipelines,
                            resources,
                            encoder,
                        };
                        self.replay_shader_fill(&op, &mut ctx, target)?;
                    }
                    DrawItem::Spatial(mut op) => {
                        let _ = std::mem::replace(&mut initial_load, wgpu::LoadOp::Load);
                        let mut ctx = ReplayContext {
                            viewport_size,
                            surface_format,
                            device,
                            queue,
                            pipelines,
                            resources,
                            encoder,
                        };
                        let prepared = ahead.take_prepared(index);
                        self.replay_spatial(
                            &mut op,
                            prepared,
                            Some(segment_pool),
                            &mut ctx,
                            target,
                        )?;
                    }
                    DrawItem::Filter(mut op) => self.replay_filter(
                        &mut op,
                        viewport_size,
                        surface_format,
                        device,
                        queue,
                        pipelines,
                        resources,
                        encoder,
                        target,
                        Some(segment_pool),
                    )?,
                }
            }
            Ok(())
        })();
        resources.release_frame_graph();
        crate::scene3d::join_scenes_ahead(ahead, encoder, resources);
        loop_res
    }

    /// Re-integrate offscreen draw content back into the parent draw order.
    ///
    /// Fallback path used when full offscreen render-to-texture compositing is
    /// not needed (opacity ≈ 1.0, white tint).  Appends the offscreen segments
    /// and draw items into the provided target collections.
    ///
    /// When `_opacity` < 1.0 this produces incorrect results for overlapping
    /// children (each child gets independent alpha instead of the group being
    /// composited as a unit), but it preserves existing behavior until the full
    /// offscreen path is wired for all cases.
    pub(super) fn reintegrate_offscreen_content(
        offscreen_segment: Box<DrawSegment>,
        offscreen_order: Vec<DrawItem>,
        _opacity: f32,
        draw_order: &mut Vec<DrawItem>,
    ) {
        for item in offscreen_order {
            draw_order.push(item);
        }
        if !offscreen_segment.is_empty() {
            draw_order.push(DrawItem::Segment(offscreen_segment.seal_boxed()));
        }
    }

    pub(crate) fn replay_shader_fill(
        &mut self,
        op: &crate::record::command_ir::ShaderFillOp,
        ctx: &mut ReplayContext<'_>,
        target: crate::frame::RenderTarget<'_>,
    ) -> crate::error::Result<()> {
        let viewport_size = ctx.viewport_size;
        let surface_format = ctx.surface_format;
        let ReplayContext {
            device,
            queue,
            pipelines,
            resources,
            encoder,
            ..
        } = ctx;
        let device = *device;
        let queue = *queue;
        let pipelines: &mut PipelineSet = pipelines;
        let resources: &mut GpuResources = resources;
        let encoder: &mut crate::frame::encoder::FrameEncoder = encoder;
        use bytemuck::cast_slice;
        use flui_foundation::geometry::Rect;
        use flui_painting::paint::{BlendMode, FilterQuality, TileMode};

        let needs_isolated_composite =
            op.blend.is_advanced() || crate::pipelines::variants::coverage_must_not_fold(op.blend);

        let mesh_buffers = if let Some((ref positions, ref indices)) = op.mesh {
            let (vb, ib) = resources
                .buffer_pool_mut()
                .acquire_vertex_and_index_buffers_with_belt(
                    device,
                    encoder.untallied(),
                    "FLUI ShaderFill Mesh VB",
                    cast_slice(positions),
                    "FLUI ShaderFill Mesh IB",
                    cast_slice(indices),
                );
            Some((vb.clone(), ib.clone(), indices.len() as u32))
        } else {
            None
        };
        let is_mesh = mesh_buffers.is_some();

        let encode_tile = |m: TileMode| -> u32 {
            match m {
                TileMode::Clamp => 0,
                TileMode::Repeat => 1,
                TileMode::Mirror => 2,
                TileMode::Decal => 3,
            }
        };

        let prepared_image = match &op.payload {
            crate::record::command_ir::ShaderFillPayload::Image(img_shader) => {
                let Some(image) = &img_shader.image else {
                    return Ok(());
                };
                let wants_mips = matches!(
                    img_shader.filter_quality,
                    Some(FilterQuality::Medium | FilterQuality::High)
                );
                let (view, atlas_uv, mip_count, is_standalone) = match resources
                    .texture_cache_mut()
                    .load_image_with_options(image, wants_mips)
                {
                    Ok(entry) => (
                        entry.view.clone(),
                        entry.uv_rect.unwrap_or([0.0, 0.0, 1.0, 1.0]),
                        entry.mip_count,
                        entry.uv_rect.is_none(),
                    ),
                    Err(_) => return Ok(()),
                };
                resources
                    .texture_cache_mut()
                    .encode_pending_mipmaps(encoder);
                Some((
                    image.width(),
                    image.height(),
                    view,
                    atlas_uv,
                    mip_count,
                    is_standalone,
                    img_shader,
                ))
            }
            crate::record::command_ir::ShaderFillPayload::Fragment(_) => None,
        };

        let draw_mode = if needs_isolated_composite {
            BlendMode::SrcOver
        } else {
            op.blend
        };

        let (offscreen, prev_origin, prev_uniform_size, pass_vp, pass_scissor) =
            if needs_isolated_composite {
                let Some(dev_bounds) =
                    shader_fill_device_bounds(op, viewport_size, self.attachment_origin)
                else {
                    return Ok(());
                };
                let covered = flui_foundation::geometry::cover(dev_bounds);
                let ox = covered.left().max(0.0) as i64;
                let oy = covered.top().max(0.0) as i64;
                let tw = (covered.width().ceil() as u32).max(1);
                let th = (covered.height().ceil() as u32).max(1);
                let pooled = resources
                    .layer_texture_pool_mut()
                    .acquire(tw, th, surface_format);
                let new_origin = self.attachment_origin.offset(ox, oy);
                let prev_origin = std::mem::replace(&mut self.attachment_origin, new_origin);
                let prev_size = std::mem::replace(&mut self.uniform_size, (tw, th));
                self.viewport_bind_group =
                    match self.prepare_unclipped_binding(device, pipelines, resources) {
                        Ok(bg) => bg,
                        Err(err) => {
                            self.attachment_origin = prev_origin;
                            self.uniform_size = prev_size;
                            resources.layer_texture_pool_mut().release(pooled);
                            return Err(err);
                        }
                    };
                let tile_bounds = Rect::from_xywh(
                    f64::from(ox as i32) + prev_origin.x as f64,
                    f64::from(oy as i32) + prev_origin.y as f64,
                    f64::from(tw),
                    f64::from(th),
                );
                (
                    Some((pooled, tile_bounds, (tw, th))),
                    prev_origin,
                    prev_size,
                    (tw, th),
                    None,
                )
            } else {
                let prev_size = std::mem::replace(&mut self.uniform_size, viewport_size);
                let binding = self.prepare_clip_binding_with_mapping(
                    op.attachment_to_root,
                    false,
                    &op.clip,
                    false,
                    clip::MaskFootprint::from_scissor(
                        op.scissor,
                        viewport_size,
                        self.attachment_origin,
                    ),
                    viewport_size,
                    device,
                    pipelines,
                    resources,
                    encoder,
                );
                self.uniform_size = prev_size;
                self.viewport_bind_group = binding?;
                (
                    None,
                    self.attachment_origin,
                    self.uniform_size,
                    viewport_size,
                    op.scissor,
                )
            };

        let draw_result = (|| -> crate::error::Result<()> {
            let Some((gpu_dev, frag_pipes)) = pipelines.fragment_programs_on(device) else {
                return Err(crate::error::Error::InvalidFragmentShader {
                    label: "fragment_program".to_owned(),
                    reason: "fragment program pipelines unavailable for target format".to_owned(),
                });
            };

            let pass_view = offscreen
                .as_ref()
                .map_or(target.view, |(tex, _, _)| tex.view());
            let pass_load = if offscreen.is_some() {
                wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
            } else {
                wgpu::LoadOp::Load
            };

            if let Some((img_w, img_h, view, atlas_uv, mip_count, is_standalone, img_shader)) =
                prepared_image
            {
                let use_nearest = img_shader.filter_quality == Some(FilterQuality::None);
                let use_mip_lod = !use_nearest && mip_count > 1;
                let flag_bits = u32::from(use_mip_lod)
                    | (u32::from(is_standalone) << 1)
                    | (u32::from(is_mesh) << 2);
                let (inv_row0, inv_row1) = invert_3x3_affine(img_shader.transform);
                let u = crate::pipelines::fragment_program::ImageShaderUniforms {
                    bounds: op.bounds,
                    corner_radii: op.corner_radii,
                    transform: op.transform,
                    transform_translate: op.transform_translate,
                    inv_row0,
                    inv_row1,
                    image_meta: [img_w as f32, img_h as f32, op.opacity, 0.0],
                    atlas_uv,
                    flags: [
                        encode_tile(img_shader.tile_mode_x),
                        encode_tile(img_shader.tile_mode_y),
                        0,
                        flag_bits,
                    ],
                };
                let u_slice = resources.uniform_pool_mut().alloc(cast_slice(&[u]));
                let sampler = if use_nearest {
                    &frag_pipes.nearest_sampler
                } else {
                    &frag_pipes.linear_sampler
                };
                let bg1 = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("FLUI ImageShader BindGroup"),
                    layout: &frag_pipes.image_shader_layout,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: u_slice.as_binding_resource(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::TextureView(&view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 2,
                            resource: wgpu::BindingResource::Sampler(sampler),
                        },
                    ],
                });
                let render_pipe = frag_pipes.get_or_build_image_shader(gpu_dev, draw_mode, is_mesh);
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("FLUI ImageShader Pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: pass_view,
                        resolve_target: None,
                        depth_slice: None,
                        ops: wgpu::Operations {
                            load: pass_load,
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                if !flush::set_clamped_scissor(
                    &mut pass,
                    pass_scissor,
                    pass_vp,
                    if offscreen.is_some() {
                        AttachmentOrigin::ROOT
                    } else {
                        self.attachment_origin
                    },
                ) {
                    return Ok(());
                }
                pass.set_pipeline(render_pipe);
                pass.set_bind_group(0, &self.viewport_bind_group, &[]);
                pass.set_bind_group(1, &bg1, &[]);
                pass.set_bind_group(2, &self.identity_clip_table_bind_group, &[]);
                if let Some((ref vb, ref ib, index_count)) = mesh_buffers {
                    pass.set_vertex_buffer(0, vb.slice(..));
                    pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(0..index_count, 0, 0..1);
                } else {
                    pass.draw(0..6, 0..1);
                }
            } else if let crate::record::command_ir::ShaderFillPayload::Fragment(frag) = &op.payload
            {
                let mut host = crate::pipelines::fragment_program::FragmentProgramHostUniforms {
                    bounds: op.bounds,
                    corner_radii: op.corner_radii,
                    transform: op.transform,
                    transform_translate: op.transform_translate,
                    paint_meta: [op.opacity, 0.0, 0.0, 0.0],
                    flags: [
                        0,
                        (frag.uniform_bytes().len() / 16) as u32,
                        u32::from(is_mesh),
                        0,
                    ],
                    user_vec4s: [[0.0; 4]; 256],
                };
                let user_bytes = frag.uniform_bytes();
                if !user_bytes.is_empty() {
                    let dst_bytes: &mut [u8] = bytemuck::cast_slice_mut(&mut host.user_vec4s);
                    let copy_len = user_bytes.len().min(dst_bytes.len());
                    dst_bytes[..copy_len].copy_from_slice(&user_bytes[..copy_len]);
                }
                let u_slice = resources.uniform_pool_mut().alloc(cast_slice(&[host]));
                let bg1 = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("FLUI FragmentProgram BindGroup"),
                    layout: &frag_pipes.host_layout,
                    entries: &[wgpu::BindGroupEntry {
                        binding: 0,
                        resource: u_slice.as_binding_resource(),
                    }],
                });
                let render_pipe = frag_pipes.ensure_fragment_program(
                    gpu_dev,
                    frag.program(),
                    draw_mode,
                    is_mesh,
                )?;
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("FLUI FragmentProgram Pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: pass_view,
                        resolve_target: None,
                        depth_slice: None,
                        ops: wgpu::Operations {
                            load: pass_load,
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                if !flush::set_clamped_scissor(
                    &mut pass,
                    pass_scissor,
                    pass_vp,
                    if offscreen.is_some() {
                        AttachmentOrigin::ROOT
                    } else {
                        self.attachment_origin
                    },
                ) {
                    return Ok(());
                }
                pass.set_pipeline(render_pipe);
                pass.set_bind_group(0, &self.viewport_bind_group, &[]);
                pass.set_bind_group(1, &bg1, &[]);
                pass.set_bind_group(2, &self.identity_clip_table_bind_group, &[]);
                if let Some((ref vb, ref ib, index_count)) = mesh_buffers {
                    pass.set_vertex_buffer(0, vb.slice(..));
                    pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(0..index_count, 0, 0..1);
                } else {
                    pass.draw(0..6, 0..1);
                }
            }
            Ok(())
        })();

        self.attachment_origin = prev_origin;
        self.uniform_size = prev_uniform_size;
        if let Ok(unclipped_bg) = self.prepare_unclipped_binding(device, pipelines, resources) {
            self.viewport_bind_group = unclipped_bg;
        }
        if let Err(err) = draw_result {
            if let Some((pooled, _, _)) = offscreen {
                resources.layer_texture_pool_mut().release(pooled);
            }
            return Err(err);
        }

        if let Some((pooled, tile_bounds, (tw, th))) = offscreen {
            let uv = [
                0.0,
                0.0,
                tw as f32 / pooled.width() as f32,
                th as f32 / pooled.height() as f32,
            ];
            let group_clip =
                (!op.clip.is_unclipped()).then(|| crate::record::command_ir::GroupClip {
                    chain: op.clip.clone(),
                });
            let composited = self.composite_group_texture_mapped(
                pooled.view(),
                crate::replay::composite::GroupCompositeSpec {
                    bounds: tile_bounds,
                    uv,
                    foreground_sampling: wgpu::FilterMode::Nearest,
                    opacity: 1.0,
                    tint: [1.0; 3],
                    mode: op.blend,
                    clip: group_clip.as_ref(),
                    attachment_to_root: op.attachment_to_root,
                    scissor: op.scissor,
                },
                &mut ReplayContext {
                    viewport_size,
                    surface_format,
                    device,
                    queue,
                    pipelines,
                    resources,
                    encoder,
                },
                target,
            );
            resources.layer_texture_pool_mut().release(pooled);
            composited?;
        }
        Ok(())
    }
}

fn shader_fill_device_bounds(
    op: &crate::record::command_ir::ShaderFillOp,
    viewport_size: (u32, u32),
    origin: AttachmentOrigin,
) -> Option<flui_foundation::geometry::Rect<f64>> {
    let w = f64::from(op.bounds[2]);
    let h = f64::from(op.bounds[3]);
    let m00 = f64::from(op.transform[0]);
    let m01 = f64::from(op.transform[1]);
    let m10 = f64::from(op.transform[2]);
    let m11 = f64::from(op.transform[3]);
    let tx = f64::from(op.transform_translate[0]) - origin.x as f64;
    let ty = f64::from(op.transform_translate[1]) - origin.y as f64;
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for (lx, ly) in [(0.0, 0.0), (w, 0.0), (0.0, h), (w, h)] {
        let dx = m00 * lx + m10 * ly + tx;
        let dy = m01 * lx + m11 * ly + ty;
        min_x = min_x.min(dx - 2.0);
        min_y = min_y.min(dy - 2.0);
        max_x = max_x.max(dx + 2.0);
        max_y = max_y.max(dy + 2.0);
    }
    let vp_rect = flui_foundation::geometry::Rect::from_xywh(
        0.0,
        0.0,
        f64::from(viewport_size.0),
        f64::from(viewport_size.1),
    );
    flui_foundation::geometry::Rect::from_ltrb(min_x, min_y, max_x, max_y)
        .intersect(&vp_rect)
        .filter(|r| !r.is_empty())
}

fn invert_3x3_affine(matrix: Option<[[f64; 3]; 3]>) -> ([f32; 4], [f32; 4]) {
    let Some(rows) = matrix else {
        return ([1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0]);
    };
    let m00 = rows[0][0];
    let m01 = rows[0][1];
    let tx = rows[0][2];
    let m10 = rows[1][0];
    let m11 = rows[1][1];
    let ty = rows[1][2];
    let det = m00 * m11 - m01 * m10;
    if !det.is_finite() || det.abs() < 1e-12 {
        return ([1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0]);
    }
    let inv_det = 1.0 / det;
    let ia = m11 * inv_det;
    let ib = -m01 * inv_det;
    let ic = -m10 * inv_det;
    let id = m00 * inv_det;
    let itx = -(ia * tx + ib * ty);
    let ity = -(ic * tx + id * ty);
    (
        [ia as f32, ib as f32, itx as f32, 0.0],
        [ic as f32, id as f32, ity as f32, 0.0],
    )
}

pub(crate) mod clip;
pub(crate) mod clip_mask;
mod composite;
pub(crate) use composite::GroupCompositeSpec;
mod flush;
pub(crate) use flush::TextureBatchDraw;
pub(crate) mod path_shadow;
pub(crate) mod portable_coverage;
pub(crate) mod ssaa;

#[cfg(all(test, feature = "testing"))]
mod tests {
    use super::*;

    #[test]
    fn critical_reclaim_clears_glyph_bind_group_and_shrinks_scratch() {
        let Some((device, _queue)) =
            crate::tests::support::try_test_device_and_queue("GpuReplay reclaim")
        else {
            return;
        };
        let pipelines = PipelineSet::new(
            crate::pipelines::PipelineDevice::ahead(&device, None),
            wgpu::TextureFormat::Rgba8Unorm,
        );
        let mut replay = GpuReplay::new(&device, &pipelines, 64, 64);
        let mut pool =
            crate::resources::texture_pool::TexturePool::with_capacity(Arc::clone(&device), 8);

        let dummy_bg = replay.identity_clip_table_bind_group.clone();
        replay.glyph_bind_group = Some(dummy_bg.clone());
        replay.segment_clip_bindings.push(dummy_bg);
        replay.gradient_stop_cursor = 3;
        replay.gradient_stop_scratch.extend_from_slice(&[0u8; 4096]);
        replay.z_run_bounds.reserve(128);

        replay.reclaim(
            flui_foundation::memory::MemoryPressureLevel::Moderate,
            &mut pool,
        );
        assert_eq!(replay.segment_clip_bindings.len(), 0);
        assert!(
            replay.glyph_bind_group.is_some(),
            "moderate reclaim keeps glyph atlas bind group"
        );

        replay.reclaim(
            flui_foundation::memory::MemoryPressureLevel::Critical,
            &mut pool,
        );
        assert!(
            replay.glyph_bind_group.is_none(),
            "critical reclaim must drop glyph bind group so old atlas textures are freed"
        );
        assert_eq!(replay.gradient_stop_cursor, 0);
        assert_eq!(replay.gradient_stop_scratch.capacity(), 0);
        assert_eq!(replay.z_run_bounds.capacity(), 0);
    }
}
