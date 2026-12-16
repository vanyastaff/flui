//! The GPU resources a painter owns: the vertex/index buffer pool, the image
//! texture cache, the layer texture pool, the registry of external textures,
//! the glyph atlas and the uniform pool.
//!
//! [`GpuResources`] is the single owner of the four per-painter resource
//! managers behind [`crate::painter::FramePainter`]:
//!
//! | Resource                     | Sub-field                               |
//! |------------------------------|-----------------------------------------|
//! | vertex/index buffer pool     | `GpuResources::buffer_pool`             |
//! | image texture cache          | `GpuResources::texture_cache`           |
//! | layer texture pool           | `GpuResources::layer_texture_pool`      |
//! | external textures            | `GpuResources::external_texture_registry` |
//!
//! **Ownership note:** `layer_texture_pool` is owned here so that the
//! offscreen-effect passes can *borrow* it from `GpuResources` without
//! requiring a separate field on the painter. Those borrowers are the passes
//! that render into an intermediate texture — `advanced_blend`, `blur`,
//! `color_matrix`, `gamma`, and `mode` — each reaching it through
//! [`GpuResources::layer_texture_pool_mut`].
//!
//! **Lifecycle:** `PooledTexture` returns explicitly through `TexturePool::release`, `BufferPool`
//! resets its per-bucket allocation cursors on `BufferPool::reset()`, and callers run
//! `TextureCache::end_frame_maintenance` through
//! [`GpuResources::texture_cache_mut`].
//!
//! ## Borrow-split safety
//!
//! All four sub-fields are distinct struct fields. No method on this struct
//! takes `&mut` references to two sub-fields simultaneously; callers reach each
//! pool via its independent accessor. The one call site that accesses both
//! `texture_cache` and `buffer_pool` in sequence (`flush_segment_cached_images`
//! in `painter`) borrows them sequentially — `texture_cache.get()` returns a
//! cloned view before `flush_texture_batch` (which uses `buffer_pool`) is
//! called — so no `&mut` aliasing issue arises at the call site.

mod atlas;
pub(crate) mod buffer_pool;
pub(crate) mod external_textures;
pub(crate) mod glyph_atlas;
pub(crate) mod mipmap;
pub(crate) mod sample_attachments;
pub(crate) mod small_lru;
pub(crate) mod texture_cache;
pub(crate) mod texture_pool;
pub(crate) mod uniform_pool;

use std::sync::Arc;

use crate::{
    resources::buffer_pool::BufferPool,
    resources::external_textures::{ExternalAllocationLease, ExternalTextureRegistry},
    resources::texture_cache::TextureCache,
    resources::texture_pool::TexturePool,
    resources::uniform_pool::UniformPool,
};

/// Policy driving [`GpuResources::reclaim`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReclaimMode {
    /// OS memory-pressure callback (`Moderate` or `Critical`).
    Pressure(flui_foundation::memory::MemoryPressureLevel),
    /// The transient pools, which the next frame refills: dropped when no
    /// slot is shown and when the executor stands idle, keeping decoded image
    /// textures and the glyph atlas warm for the next frame.
    Transient,
}

/// Single owner of the GPU resource pools and caches used by [`crate::painter::FramePainter`].
///
/// Provides `pub(crate)` accessors for each sub-pool so call sites reach them
/// without coupling to the other pools.
pub(crate) struct GpuResources {
    domain: Arc<crate::device::domain::DeviceDomain>,
    prepared: Vec<Arc<crate::device::domain::PreparedPermit>>,
    // Identifies the pending ownership bundle, not a frame or content revision.
    // Exhaustion disables cache enrollment reuse rather than wrapping identity.
    prepared_epoch: Option<u64>,
    pending_external_leases: Vec<ExternalAllocationLease>,
    /// Per-frame vertex/index buffer pool.
    ///
    /// Resets per-bucket allocation cursors on `BufferPool::reset()` at frame end. Slice
    /// borrows inside a frame are scope-bound; the pool itself lives here for
    /// the painter's lifetime.
    buffer_pool: BufferPool,

    /// LRU texture cache with atlas packing for small images.
    ///
    /// `end_frame_maintenance` must be called **exactly once per frame** after
    /// the final `FramePainter::render` invocation. The painter forwards this
    /// call via `FramePainter::end_frame_maintenance`.
    texture_cache: TextureCache,

    /// Pool of offscreen textures used for opacity-layer compositing.
    ///
    /// Owned here so `LayerCompositor` can borrow it via
    /// `layer_texture_pool_mut`. Each acquire returns a `PooledTexture` handle
    /// that callers return via `TexturePool::release`.
    layer_texture_pool: TexturePool,

    /// The four-sample attachments of the passes that draw tessellated
    /// geometry (ADR-0454 §3), outside the prepared-resource budget.
    sample_attachments: sample_attachments::SampleAttachments,

    /// Registry for externally-managed textures (video, camera, platform).
    ///
    /// Exposed via `FramePainter::external_texture_registry[_mut]` which
    /// delegate here.
    external_texture_registry: ExternalTextureRegistry,

    /// Reusable uniform-buffer pool for the filter/composite passes.
    ///
    /// `reset_frame` must run **exactly once per frame** (after the final
    /// submit) via `FramePainter::end_frame_maintenance`, NOT at the per-`render`
    /// `buffer_pool` reset, which would alias a backdrop-flush uniform with a
    /// final-render uniform in the same frame. See [`UniformPool`].
    uniform_pool: UniformPool,

    /// The frame's one render graph and its bound transients (ADR-0429).
    frame_graph: crate::graph::FrameGraph,

    /// Bounded LRU cache of 1D and 3D GPU color lookup textures keyed by `ColorLut::id()`.
    luts: crate::filters::lut::LutCache,

    /// Persistent 3D mesh buffers, shadow map, and MSAA / Depth / WBOIT attachments.
    scene3d: crate::scene3d::Scene3dResources,

    /// Per-pass GPU timestamp profiler for `RenderGraph` passes.
    pass_profiler: crate::device::pass_profiler::GpuPassProfiler,

    /// Cumulative per-frame clip mask membership work (reset each frame).
    frame_clip_work: usize,
    /// Cumulative per-frame offscreen filter sampling work (reset each frame).
    frame_effect_work: usize,
}

impl GpuResources {
    /// The resource managers of a test that builds no pipeline library: the
    /// mipmap downsampler is built here, outside the driver's cache.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn new(domain: Arc<crate::device::domain::DeviceDomain>) -> Self {
        let mipmaps = mipmap::GpuMipmapGenerator::new(
            crate::pipelines::PipelineDevice::uncached(domain.device()),
            texture_cache::IMAGE_TEXTURE_FORMAT,
        );
        Self::with_mipmaps(domain, mipmaps)
    }

    /// Construct all four resource managers; the image cache generates mip
    /// levels with `mipmaps`, which the pipeline library built (ADR-0420 §2).
    ///
    /// `layer_texture_pool` is built **last** because it consumes `device` by
    /// value (`TexturePool::with_capacity(device, …)`); the other three clone
    /// the `Arc` first.
    pub(crate) fn with_mipmaps(
        domain: Arc<crate::device::domain::DeviceDomain>,
        mipmaps: mipmap::GpuMipmapGenerator,
    ) -> Self {
        let device = Arc::clone(domain.device());
        let queue = Arc::clone(domain.queue());
        let buffer_pool = BufferPool::new(Arc::clone(&device));
        // Built before `texture_cache` consumes `queue` (and `layer_texture_pool`
        // consumes `device`): the uniform pool keeps its own `Arc` clones.
        let uniform_pool = UniformPool::new(device.clone(), queue.clone());
        let scene3d = crate::scene3d::Scene3dResources::new(&device);
        let pass_profiler = crate::device::pass_profiler::GpuPassProfiler::new(&device, &queue);
        let texture_cache = TextureCache::new(device.clone(), queue, mipmaps);
        let external_texture_registry = ExternalTextureRegistry::new(&domain);
        let sample_attachments = sample_attachments::SampleAttachments::new(Arc::clone(&device));
        let layer_texture_pool = TexturePool::with_capacity(device, 16);

        Self {
            domain,
            prepared: Vec::new(),
            prepared_epoch: Some(0),
            pending_external_leases: Vec::new(),
            buffer_pool,
            texture_cache,
            layer_texture_pool,
            sample_attachments,
            external_texture_registry,
            uniform_pool,
            frame_graph: crate::graph::FrameGraph::default(),
            luts: crate::filters::lut::LutCache::new(),
            scene3d,
            pass_profiler,
            frame_clip_work: 0,
            frame_effect_work: 0,
        }
    }

    // -------------------------------------------------------------------------
    // BufferPool accessors
    // -------------------------------------------------------------------------

    /// Admit new prepared resources before allocation; submission owns their retirement.
    pub(crate) fn reserve_prepared(
        &mut self,
        cost: crate::device::domain::PreparedCost,
    ) -> crate::error::Result<()> {
        let permit = self.domain.reserve(cost)?;
        self.retain_external_binding_charge(&permit)
    }

    /// Reset cumulative replay-side clip and filter work counters at the start
    /// of an outer frame.
    pub(crate) fn reset_frame_work(&mut self) {
        self.frame_clip_work = 0;
        self.frame_effect_work = 0;
    }

    /// Admit cumulative clip membership work for the active frame.
    pub(crate) fn admit_clip_work(&mut self, work: usize) -> crate::error::Result<()> {
        const LIMIT: usize = 1_000_000_000;
        match self.frame_clip_work.checked_add(work) {
            Some(next) if next <= LIMIT => {
                self.frame_clip_work = next;
                Ok(())
            }
            _ => Err(crate::error::Error::PreparedResourceLimit {
                resource: "cumulative clip membership work",
                requested: self.frame_clip_work.saturating_add(work),
                limit: LIMIT,
            }),
        }
    }

    /// Admit cumulative texture sampling work before encoding filter passes.
    pub(crate) fn admit_effect_work(&mut self, work: usize) -> crate::error::Result<()> {
        const LIMIT: usize = 1_000_000_000;
        match self.frame_effect_work.checked_add(work) {
            Some(next) if next <= LIMIT => {
                self.frame_effect_work = next;
                Ok(())
            }
            _ => Err(crate::error::Error::PreparedResourceLimit {
                resource: "cumulative effect sampling work",
                requested: self.frame_effect_work.saturating_add(work),
                limit: LIMIT,
            }),
        }
    }

    /// Admit a foreground filter before any offscreen allocation or GPU pass.
    /// Charges conservative H/V destination storage and per-pass preparation;
    /// reusable idle pool residency remains a separate accounting scope.
    pub(crate) fn admit_foreground_filter(
        &mut self,
        input_dim: (u32, u32),
        format: wgpu::TextureFormat,
        passes: &[crate::record::command_ir::ImageFilterPass],
        pass_frames: &[crate::record::command_ir::FilterFrame],
    ) -> crate::error::Result<()> {
        use crate::record::command_ir::ImageFilterPass;
        let limit = self.domain.device().limits().max_texture_dimension_2d;
        let check_dim = |dim: (u32, u32)| -> crate::error::Result<usize> {
            if dim.0 == 0 || dim.1 == 0 || dim.0.max(dim.1) > limit {
                return Err(crate::error::Error::PreparedResourceLimit {
                    resource: "foreground filter dimension",
                    requested: dim.0.max(dim.1) as usize,
                    limit: limit as usize,
                });
            }
            (dim.0 as usize)
                .checked_mul(dim.1 as usize)
                .ok_or(crate::error::Error::PreparedResourceOverflow)
        };
        let overflow = || crate::error::Error::PreparedResourceOverflow;
        let mut max_pixels = check_dim(input_dim)?;
        let mut work = 0usize;
        let mut subpasses = 0usize;
        for (idx, pass) in passes.iter().enumerate() {
            let pass_dim = pass_frames.get(idx).map_or(input_dim, |frame| frame.dim);
            let pass_pixels = check_dim(pass_dim)?;
            max_pixels = max_pixels.max(pass_pixels);
            let (rx, ry) = pass.support_radius()?;
            let (pass_work, count) = match pass {
                ImageFilterPass::Blur {
                    sigma_x,
                    sigma_y,
                    tile_mode,
                } => crate::filters::blur::blur_sampling_work(
                    *sigma_x, *sigma_y, *tile_mode, pass_dim,
                )
                .ok_or_else(overflow)?,
                ImageFilterPass::Morph { .. } => {
                    let taps = (rx as usize)
                        .checked_add(ry as usize)
                        .and_then(|r| r.checked_mul(2))
                        .and_then(|r| r.checked_add(2))
                        .ok_or_else(overflow)?;
                    (pass_pixels.checked_mul(taps).ok_or_else(overflow)?, 2)
                }
                ImageFilterPass::ColorMatrix(_) | ImageFilterPass::Lut(_) => (pass_pixels, 1),
                ImageFilterPass::Projective(pass) => (
                    pass_pixels
                        .checked_mul(pass.filter.taps())
                        .ok_or_else(overflow)?,
                    1,
                ),
                ImageFilterPass::Resample { filter, .. } => (
                    pass_pixels
                        .checked_mul(filter.taps())
                        .ok_or_else(overflow)?,
                    1,
                ),
                ImageFilterPass::Identity => (0, 0),
            };
            work = work.checked_add(pass_work).ok_or_else(overflow)?;
            subpasses = subpasses.checked_add(count).ok_or_else(overflow)?;
        }
        self.admit_effect_work(work)?;
        let texel_bytes = format.block_copy_size(None).ok_or_else(overflow)? as usize;
        let uniform_bytes = subpasses.checked_mul(80).ok_or_else(overflow)?;
        let destinations = if subpasses == 0 { 0 } else { 2 };
        let bytes = max_pixels
            .checked_mul(texel_bytes)
            .and_then(|v| v.checked_mul(destinations))
            .and_then(|v| v.checked_add(uniform_bytes))
            .ok_or_else(overflow)?;
        let objects = subpasses.checked_mul(6).ok_or_else(overflow)?;
        self.reserve_prepared(crate::device::domain::PreparedCost {
            gpu_bytes: bytes,
            cpu_bytes: subpasses.checked_mul(64).ok_or_else(overflow)?,
            objects,
        })
    }

    /// Admit attachment storage for an input or nested target in a foreground
    /// filter domain. The caller separately admits pass work and metadata.
    pub(crate) fn admit_foreground_target(
        &mut self,
        dimensions: (u32, u32),
        format: wgpu::TextureFormat,
        count: usize,
    ) -> crate::error::Result<()> {
        let limit = self.domain.device().limits().max_texture_dimension_2d;
        if dimensions.0 == 0 || dimensions.1 == 0 || dimensions.0.max(dimensions.1) > limit {
            return Err(crate::error::Error::PreparedResourceLimit {
                resource: "foreground attachment dimension",
                requested: dimensions.0.max(dimensions.1) as usize,
                limit: limit as usize,
            });
        }
        let overflow = || crate::error::Error::PreparedResourceOverflow;
        let texel_bytes = format.block_copy_size(None).ok_or_else(overflow)? as usize;
        let bytes = (dimensions.0 as usize)
            .checked_mul(dimensions.1 as usize)
            .and_then(|pixels| pixels.checked_mul(texel_bytes))
            .and_then(|bytes| bytes.checked_mul(count))
            .ok_or_else(overflow)?;
        self.reserve_prepared(crate::device::domain::PreparedCost {
            gpu_bytes: bytes,
            cpu_bytes: 0,
            objects: count.checked_mul(2).ok_or_else(overflow)?,
        })
    }

    pub(crate) fn prepared_epoch(&self) -> Option<u64> {
        self.prepared_epoch
    }

    pub(crate) fn take_prepared_permits(
        &mut self,
    ) -> Vec<Arc<crate::device::domain::PreparedPermit>> {
        let permits = std::mem::take(&mut self.prepared);
        self.prepared_epoch = self.prepared_epoch.and_then(|epoch| epoch.checked_add(1));
        permits
    }

    pub(crate) fn drain_prepared_permits_into(
        &mut self,
        dst: &mut crate::device::domain::SubmissionPermits,
    ) {
        if !self.prepared.is_empty() {
            dst.extend(self.prepared.drain(..));
        }
        self.prepared_epoch = self.prepared_epoch.and_then(|epoch| epoch.checked_add(1));
    }

    pub(crate) fn retain_external_lease(
        &mut self,
        lease: ExternalAllocationLease,
    ) -> crate::error::Result<()> {
        if !lease.is_for_domain(&self.domain) {
            return Err(crate::error::Error::from(
                crate::error::ExternalTextureError::ForeignOwner,
            ));
        }
        // Adjacent uses of one allocation need only one completion reference.
        if self
            .pending_external_leases
            .last()
            .is_some_and(|previous| previous.is_same_allocation(&lease))
        {
            return Ok(());
        }
        let capacity = self.pending_external_leases.capacity();
        let needed = self
            .pending_external_leases
            .len()
            .checked_add(1)
            .ok_or(crate::error::Error::PreparedResourceOverflow)?;
        let target = if needed > capacity {
            capacity
                .checked_mul(2)
                .ok_or(crate::error::Error::PreparedResourceOverflow)?
                .max(needed)
                .max(4)
        } else {
            capacity
        };
        let bytes = target
            .saturating_sub(capacity)
            .checked_mul(std::mem::size_of::<ExternalAllocationLease>())
            .ok_or(crate::error::Error::PreparedResourceOverflow)?;
        self.reserve_prepared(crate::device::domain::PreparedCost {
            gpu_bytes: 0,
            cpu_bytes: bytes,
            objects: 1,
        })?;
        if target > capacity {
            self.pending_external_leases
                .try_reserve_exact(target - self.pending_external_leases.len())
                .map_err(|source| crate::error::Error::PreparedResourceAllocation {
                    resource: "external lease references",
                    source,
                })?;
        }
        self.pending_external_leases.push(lease);
        Ok(())
    }

    pub(crate) fn reserve_external_binding(
        &mut self,
        cost: crate::device::domain::PreparedCost,
    ) -> crate::error::Result<Arc<crate::device::domain::PreparedPermit>> {
        let permit = self.domain.reserve(cost)?;
        self.retain_external_binding_charge(&permit)?;
        Ok(permit)
    }

    pub(crate) fn retain_external_binding_charge(
        &mut self,
        permit: &Arc<crate::device::domain::PreparedPermit>,
    ) -> crate::error::Result<()> {
        if self
            .prepared
            .last()
            .is_some_and(|previous| Arc::ptr_eq(previous, permit))
        {
            return Ok(());
        }
        let capacity = self.prepared.capacity();
        let needed = self
            .prepared
            .len()
            .checked_add(1)
            .ok_or(crate::error::Error::PreparedResourceOverflow)?;
        if needed > capacity {
            // Growth also needs a slot for its own infallible retirement charge.
            let target = capacity
                .checked_mul(2)
                .and_then(|grown| {
                    needed
                        .checked_add(1)
                        .map(|minimum| grown.max(minimum).max(4))
                })
                .ok_or(crate::error::Error::PreparedResourceOverflow)?;
            let bytes = target
                .saturating_sub(capacity)
                .checked_mul(std::mem::size_of::<
                    Arc<crate::device::domain::PreparedPermit>,
                >())
                .ok_or(crate::error::Error::PreparedResourceOverflow)?;
            let metadata = self.domain.reserve(crate::device::domain::PreparedCost {
                gpu_bytes: 0,
                cpu_bytes: bytes,
                objects: 0,
            })?;
            self.prepared
                .try_reserve_exact(target - self.prepared.len())
                .map_err(|source| crate::error::Error::PreparedResourceAllocation {
                    resource: "prepared external binding references",
                    source,
                })?;
            self.prepared.push(metadata);
        }
        self.prepared.push(Arc::clone(permit));
        Ok(())
    }

    pub(crate) fn take_external_leases(&mut self) -> Vec<ExternalAllocationLease> {
        std::mem::take(&mut self.pending_external_leases)
    }

    /// Exclusive reference to the per-frame vertex/index buffer pool.
    pub(crate) fn buffer_pool_mut(&mut self) -> &mut BufferPool {
        &mut self.buffer_pool
    }

    // -------------------------------------------------------------------------
    // TextureCache accessors
    // -------------------------------------------------------------------------

    /// Shared reference to the LRU texture cache.
    pub(crate) fn texture_cache(&self) -> &TextureCache {
        &self.texture_cache
    }

    /// Exclusive reference to the LRU texture cache.
    pub(crate) fn texture_cache_mut(&mut self) -> &mut TextureCache {
        &mut self.texture_cache
    }

    // -------------------------------------------------------------------------
    // TexturePool accessor
    // -------------------------------------------------------------------------

    /// Exclusive reference to the offscreen layer texture pool.
    ///
    /// `LayerCompositor` borrows this from `GpuResources` to
    /// acquire and return offscreen compositing textures.
    pub(crate) fn layer_texture_pool_mut(&mut self) -> &mut TexturePool {
        &mut self.layer_texture_pool
    }

    /// The four-sample attachments of the passes that draw tessellated
    /// geometry (ADR-0454 §3).
    pub(crate) fn sample_attachments_mut(&mut self) -> &mut sample_attachments::SampleAttachments {
        &mut self.sample_attachments
    }

    /// The textures the offscreen pool and the attachment cache created
    /// since the last call, which a frame reports as
    /// `GpuWork::texture_creations`.
    pub(crate) fn take_texture_creations(&mut self) -> u64 {
        self.layer_texture_pool
            .take_creations()
            .saturating_add(self.sample_attachments.take_creations())
    }

    // -------------------------------------------------------------------------
    // UniformPool accessor
    // -------------------------------------------------------------------------

    /// Exclusive reference to the reusable filter/composite uniform-buffer pool.
    pub(crate) fn uniform_pool_mut(&mut self) -> &mut UniformPool {
        &mut self.uniform_pool
    }

    /// The frame's render graph, for replay to find a lowered op's stages.
    pub(crate) fn frame_graph(&self) -> &crate::graph::FrameGraph {
        &self.frame_graph
    }

    /// Split-borrow the frame graph beside the `UniformPool` and the
    /// `GpuPassProfiler` its passes write through.
    pub(crate) fn frame_graph_parts_mut(
        &mut self,
    ) -> (
        &crate::graph::FrameGraph,
        &mut UniformPool,
        &mut crate::device::pass_profiler::GpuPassProfiler,
    ) {
        (
            &self.frame_graph,
            &mut self.uniform_pool,
            &mut self.pass_profiler,
        )
    }

    /// Lowers `items` onto the frame graph and binds its transients from the
    /// layer pool (ADR-0429).
    pub(crate) fn lower_frame(
        &mut self,
        items: &mut [crate::record::command_ir::DrawItem],
        root: crate::graph::frame::FrameAttachment,
        format: wgpu::TextureFormat,
        max_extent: u32,
    ) -> Result<(), crate::graph::compile::CompileError> {
        self.frame_graph.lower(
            items,
            root,
            format,
            max_extent,
            &mut self.layer_texture_pool,
        )
    }

    /// Returns the frame graph's bound textures to the layer pool.
    pub(crate) fn release_frame_graph(&mut self) {
        self.frame_graph.release(&mut self.layer_texture_pool);
    }

    /// Fetch or upload the GPU texture for `lut` (bounded at `32` LRU entries),
    /// returning a split borrow alongside `uniform_pool` and `pass_profiler`.
    pub(crate) fn lut_and_pools_mut(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        lut: &flui_painting::paint::ColorLut,
    ) -> (
        &crate::filters::lut::CachedLutGpu,
        &mut UniformPool,
        &mut crate::device::pass_profiler::GpuPassProfiler,
    ) {
        (
            self.luts.get_or_upload(device, queue, lut),
            &mut self.uniform_pool,
            &mut self.pass_profiler,
        )
    }

    /// Advance frame recency clocks and sweep idle attachments.
    pub(crate) fn end_frame_caches(&mut self) {
        self.luts.end_frame();
        self.layer_texture_pool.end_frame();
        self.sample_attachments.end_frame();
        self.scene3d.end_frame();
    }

    /// Reclaim GPU resource pools in the required ownership order:
    /// return filter transients and replay-held clip masks to
    /// `layer_texture_pool` before trimming `layer_texture_pool`.
    pub(crate) fn reclaim(
        &mut self,
        mode: ReclaimMode,
        release_replay: impl FnOnce(&mut TexturePool),
    ) {
        use flui_foundation::memory::MemoryPressureLevel;
        match mode {
            ReclaimMode::Pressure(level) => {
                self.texture_cache.reclaim(level);
                self.uniform_pool.reclaim(level);
                self.luts.reclaim(level);
                self.frame_graph.release(&mut self.layer_texture_pool);
                self.scene3d.reclaim(level);
                release_replay(&mut self.layer_texture_pool);
                self.layer_texture_pool.reclaim(level);
                self.buffer_pool.reclaim(level);
                self.sample_attachments.clear();
            }
            ReclaimMode::Transient => {
                self.buffer_pool.reclaim(MemoryPressureLevel::Critical);
                self.uniform_pool.reclaim(MemoryPressureLevel::Critical);
                self.luts.reclaim(MemoryPressureLevel::Moderate);
                self.frame_graph.release(&mut self.layer_texture_pool);
                self.scene3d.reclaim(MemoryPressureLevel::Moderate);
                release_replay(&mut self.layer_texture_pool);
                self.layer_texture_pool
                    .reclaim(MemoryPressureLevel::Critical);
                self.sample_attachments.clear();
            }
        }
    }

    /// Holds a texture of the layer pool as a filter transient, as a filter
    /// pass that unwound before its release leaves it.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn hold_filter_transient(&mut self) {
        let texture = self
            .layer_texture_pool
            .acquire(32, 32, wgpu::TextureFormat::Rgba8Unorm);
        self.frame_graph.hold(texture);
    }

    /// Idle bytes of the pooled offscreen textures and capacity bytes of the
    /// vertex/index buffer pool, apart: `(textures, buffers)`.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn transient_scratch_bytes(&self) -> (usize, usize) {
        (
            self.layer_texture_pool.idle_bytes(),
            self.buffer_pool.total_capacity_bytes(),
        )
    }

    /// Returns the live surfaces that prepared scenes sample to the layer
    /// pool: called once the recordings that sample them are ordered before
    /// any later use of the pool's textures in the frame (ADR-0432). Only
    /// those held from position `from` on: a scene recorded in place inside
    /// another's live surface releases its own, never a prepared sibling's.
    pub(crate) fn release_scene3d_live(&mut self, from: usize) {
        let from = from.min(self.scene3d.held_live.len());
        for texture in self.scene3d.held_live.drain(from..) {
            self.layer_texture_pool.release(texture);
        }
    }

    pub(crate) fn scene3d(&self) -> &crate::scene3d::Scene3dResources {
        &self.scene3d
    }

    pub(crate) fn scene3d_mut(&mut self) -> &mut crate::scene3d::Scene3dResources {
        &mut self.scene3d
    }

    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn pass_profiler(&self) -> &crate::device::pass_profiler::GpuPassProfiler {
        &self.pass_profiler
    }

    pub(crate) fn pass_profiler_mut(
        &mut self,
    ) -> &mut crate::device::pass_profiler::GpuPassProfiler {
        &mut self.pass_profiler
    }

    // -------------------------------------------------------------------------
    // ExternalTextureRegistry accessors
    // -------------------------------------------------------------------------

    /// Shared reference to the external texture registry.
    pub(crate) fn external_texture_registry(&self) -> &ExternalTextureRegistry {
        &self.external_texture_registry
    }

    /// Exclusive reference to the external texture registry.
    pub(crate) fn external_texture_registry_mut(&mut self) -> &mut ExternalTextureRegistry {
        &mut self.external_texture_registry
    }
}
