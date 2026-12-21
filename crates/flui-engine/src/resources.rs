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
//! resets its per-bucket allocation cursors on `BufferPool::reset()`, and every pool and cache
//! here is a holder of [`memory::MemoryLedger`], whose one order the painter's memory pass runs
//! over [`GpuResources::memory_holders`] (ADR-0461).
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
pub(crate) mod generation;
pub(crate) mod glyph_atlas;
pub(crate) mod glyph_coverage;
pub(crate) mod image_range;
pub(crate) mod memory;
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

/// Single owner of the GPU resource pools and caches used by [`crate::painter::FramePainter`].
///
/// Provides `pub(crate)` accessors for each sub-pool so call sites reach them
/// without coupling to the other pools.
pub(crate) struct GpuResources {
    domain: Arc<crate::device::domain::DeviceDomain>,
    /// The book every holder of the painter charges what it keeps to
    /// (ADR-0461).
    pub(crate) memory: memory::MemoryLedger,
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

    /// Image texture cache with atlas packing for small images, a cache-class
    /// holder of `memory`.
    texture_cache: TextureCache,

    /// Pool of offscreen textures used for opacity-layer compositing.
    ///
    /// Owned here so `LayerCompositor` can borrow it via
    /// `layer_texture_pool_mut`. Each acquire returns a `PooledTexture` handle
    /// that callers return via `TexturePool::release`.
    layer_texture_pool: TexturePool,

    /// The four-sample attachments of the passes that draw tessellated
    /// geometry (ADR-0454 §3), a holder of `memory`.
    sample_attachments: sample_attachments::SampleAttachments,

    /// Registry for externally-managed textures (video, camera, platform).
    ///
    /// Exposed via `FramePainter::external_texture_registry[_mut]` which
    /// delegate here.
    external_texture_registry: ExternalTextureRegistry,

    /// Reusable uniform-buffer pool for the filter/composite passes.
    ///
    /// `reset_frame` must run **exactly once per frame** (after the final
    /// submit) via `FramePainter::finish_frame`, NOT at the per-`render`
    /// `buffer_pool` reset, which would alias a backdrop-flush uniform with a
    /// final-render uniform in the same frame. See [`UniformPool`].
    uniform_pool: UniformPool,

    /// The frame's one render graph and its bound transients (ADR-0429).
    frame_graph: crate::graph::FrameGraph,

    /// Bounded LRU cache of 1D and 3D GPU color lookup textures keyed by `ColorLut::id()`.
    luts: crate::filters::lut::LutCache,

    /// Persistent 3D mesh buffers, shadow map, and MSAA / Depth / WBOIT attachments.
    scene3d: crate::scene3d::Scene3dResources,

    /// The still scenes' images each window keeps, lent by the GPU context
    /// for a draw or a memory pass (ADR-0473).
    scene_images: crate::scene3d::SceneImageHolder,

    /// The pass scopes the drawing slot's timestamp ring lends the frame's
    /// content while armed (ADR-0459 §1).
    pass_scopes: crate::device::timestamps::PassScopeSeat,
    /// What the frame's content spent recording and lowering, taken by the
    /// frame protocol after its content step (ADR-0459 §2).
    content_phases: crate::frame::phases::ContentPhases,

    /// Cumulative per-frame clip mask membership work (reset each frame).
    frame_clip_work: usize,
    /// Cumulative per-frame offscreen filter sampling work (reset each frame).
    frame_effect_work: usize,
    /// Frame-path textures created outside a sub-pool's own counter.
    texture_creations: u64,
    /// Frame-path bind groups created outside a sub-pool's own counter.
    bind_group_creations: u64,
    /// Image shader or fragment program draws refused because a referenced
    /// image could not be loaded by the texture cache (ADR-0467 §1, §3).
    shader_images_missing: u64,
}

impl GpuResources {
    /// The resource managers of a test that builds no pipeline library: the
    /// mipmap downsampler is built here, outside the driver's cache.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn new(domain: Arc<crate::device::domain::DeviceDomain>) -> Self {
        let mipmaps = mipmap::GpuMipmapGenerator::new(crate::pipelines::PipelineDevice::uncached(
            domain.device(),
        ));
        Self::with_mipmaps(domain, mipmaps)
    }

    /// Construct all four resource managers; the image cache generates mip
    /// levels with `mipmaps`, which the pipeline library built (ADR-0456 §6).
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
        let texture_cache = TextureCache::new(device.clone(), queue, mipmaps);
        let external_texture_registry = ExternalTextureRegistry::new(&domain);
        let sample_attachments = sample_attachments::SampleAttachments::new(Arc::clone(&device));
        let layer_texture_pool = TexturePool::with_capacity(device, 16);

        Self {
            domain,
            memory: memory::MemoryLedger::default(),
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
            scene_images: crate::scene3d::SceneImageHolder::default(),
            pass_scopes: crate::device::timestamps::PassScopeSeat::default(),
            content_phases: crate::frame::phases::ContentPhases::default(),
            frame_clip_work: 0,
            frame_effect_work: 0,
            texture_creations: 0,
            bind_group_creations: 0,
            shader_images_missing: 0,
        }
    }

    /// Records one refused image-shader or fragment-program draw whose image
    /// could not be loaded by the texture cache (ADR-0467 §1).
    pub(crate) fn record_shader_image_missing(&mut self) {
        self.shader_images_missing = self.shader_images_missing.saturating_add(1);
    }

    /// Takes the count of refused shader-image draws since the last call.
    pub(crate) fn take_shader_images_missing(&mut self) -> u64 {
        std::mem::take(&mut self.shader_images_missing)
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

    /// Admit a foreground filter before any offscreen allocation or GPU pass:
    /// its sampling work and per-pass objects. Its destinations are loans of
    /// the layer pool, which the memory ledger counts.
    pub(crate) fn admit_foreground_filter(
        &mut self,
        input_dim: (u32, u32),
        passes: &[crate::record::command_ir::ImageFilterPass],
        pass_frames: &[crate::record::command_ir::FilterFrame],
    ) -> crate::error::Result<()> {
        use crate::record::command_ir::FilterFrame;
        let limit = self.domain.device().limits().max_texture_dimension_2d;
        let check_dim = |dim: (u32, u32)| -> crate::error::Result<()> {
            if dim.0 == 0 || dim.1 == 0 || dim.0.max(dim.1) > limit {
                return Err(crate::error::Error::PreparedResourceLimit {
                    resource: "foreground filter dimension",
                    requested: dim.0.max(dim.1) as usize,
                    limit: limit as usize,
                });
            }
            Ok(())
        };
        check_dim(input_dim)?;
        let mut input = FilterFrame {
            origin: crate::pixel_space::AttachmentOrigin::new(0, 0),
            dim: input_dim,
        };
        let mut steps = smallvec::SmallVec::<[_; 4]>::with_capacity(passes.len());
        for (idx, pass) in passes.iter().enumerate() {
            let output = pass_frames.get(idx).copied().unwrap_or(input);
            check_dim(output.dim)?;
            steps.push((
                pass,
                input,
                output,
                crate::filters::blur::BlurTerminal::FullRes,
            ));
            input = output;
        }
        let cost = crate::graph::frame::chain_cost(steps)?;
        self.admit_filter_chain(cost, 0)
    }

    /// Admits a filter chain of `cost`, and `held_objects` the chain's caller
    /// keeps beside its passes (a backdrop's copy): the work, and each pass's
    /// objects. Its targets are loans of the layer pool, which the memory
    /// ledger counts.
    pub(crate) fn admit_filter_chain(
        &mut self,
        cost: crate::graph::frame::ChainCost,
        held_objects: usize,
    ) -> crate::error::Result<()> {
        let overflow = || crate::error::Error::PreparedResourceOverflow;
        self.admit_effect_work(cost.work)?;
        let objects = cost
            .subpasses
            .checked_mul(6)
            .and_then(|objects| objects.checked_add(held_objects))
            .ok_or_else(overflow)?;
        self.reserve_prepared(crate::device::domain::PreparedCost::objects(objects))
    }

    /// Admit `count` targets of `dimensions` for a foreground filter domain:
    /// the dimension the device allows, their objects, and their bytes under
    /// the memory ledger's hard limit, at eight bytes a texel, the widest
    /// format a layer target takes. Their bytes are loans of the layer pool,
    /// which the ledger counts; the caller separately admits pass work and
    /// metadata.
    pub(crate) fn admit_foreground_target(
        &mut self,
        dimensions: (u32, u32),
        count: usize,
    ) -> crate::error::Result<()> {
        const WIDEST_TEXEL_BYTES: u64 = 8;
        let limit = self.domain.device().limits().max_texture_dimension_2d;
        if dimensions.0 == 0 || dimensions.1 == 0 || dimensions.0.max(dimensions.1) > limit {
            return Err(crate::error::Error::PreparedResourceLimit {
                resource: "foreground attachment dimension",
                requested: dimensions.0.max(dimensions.1) as usize,
                limit: limit as usize,
            });
        }
        let bytes = u64::from(dimensions.0)
            .saturating_mul(u64::from(dimensions.1))
            .saturating_mul(WIDEST_TEXEL_BYTES)
            .saturating_mul(u64::try_from(count).unwrap_or(u64::MAX));
        self.memory.admit("foreground attachment bytes", bytes)?;
        self.reserve_prepared(crate::device::domain::PreparedCost::objects(
            count
                .checked_mul(2)
                .ok_or(crate::error::Error::PreparedResourceOverflow)?,
        ))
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
        self.reserve_prepared(crate::device::domain::PreparedCost::objects(1))?;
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
            let target = capacity
                .checked_mul(2)
                .map(|grown| grown.max(needed).max(4))
                .ok_or(crate::error::Error::PreparedResourceOverflow)?;
            self.prepared
                .try_reserve_exact(target - self.prepared.len())
                .map_err(|source| crate::error::Error::PreparedResourceAllocation {
                    resource: "prepared external binding references",
                    source,
                })?;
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

    /// Shared reference to the image texture cache.
    pub(crate) fn texture_cache(&self) -> &TextureCache {
        &self.texture_cache
    }

    /// Exclusive reference to the image texture cache.
    pub(crate) fn texture_cache_mut(&mut self) -> &mut TextureCache {
        &mut self.texture_cache
    }

    /// Split-borrow the image texture cache beside the memory ledger so
    /// uploads can admit their bytes under the hard limit before creating
    /// GPU textures.
    pub(crate) fn texture_cache_and_memory_mut(
        &mut self,
    ) -> (&mut TextureCache, &mut memory::MemoryLedger) {
        (&mut self.texture_cache, &mut self.memory)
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

    /// The attachment of `width` by `height` in `format` at `samples` for a
    /// pass opening now (ADR-0454 §3, ADR-0481 §3): one the cache holds, or one
    /// it creates once the memory ledger admits its bytes under the hard limit.
    pub(crate) fn take_sample_attachment(
        &mut self,
        width: u32,
        height: u32,
        format: wgpu::TextureFormat,
        samples: crate::pipelines::variants::Samples,
    ) -> Result<wgpu::TextureView, sample_attachments::AttachmentRefused> {
        self.sample_attachments
            .take(&mut self.memory, width, height, format, samples)
    }

    /// Atomically admits and returns `(colour, Depth16Unorm)` attachments of
    /// `width` by `height` at `samples` (ADR-0481 §3).
    pub(crate) fn take_sample_attachment_pair(
        &mut self,
        width: u32,
        height: u32,
        color_format: wgpu::TextureFormat,
        samples: crate::pipelines::variants::Samples,
    ) -> Result<(wgpu::TextureView, wgpu::TextureView), sample_attachments::AttachmentRefused> {
        self.sample_attachments
            .take_pair(&mut self.memory, width, height, color_format, samples)
    }

    /// Read-only access to the sample attachment cache for tests.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn sample_attachments(&self) -> &sample_attachments::SampleAttachments {
        &self.sample_attachments
    }

    /// Exclusive access to the memory ledger for tests.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn memory_ledger_mut(&mut self) -> &mut memory::MemoryLedger {
        &mut self.memory
    }

    /// Admits the single-sample scratch a four-sample pass that loads seeds
    /// from (ADR-0454 §3), when the layer pool holds no idle texture of its
    /// size and so creates one: its bytes under the memory ledger's hard
    /// limit and its objects. A texture already in the pool, whoever created
    /// it, the ledger counts already.
    ///
    /// # Errors
    ///
    /// [`Error::PreparedResourceLimit`] past the hard limit or the device's
    /// objects, [`Error::PreparedResourceOverflow`], and the device domain's
    /// [`Error::GpuBackpressure`] and [`Error::GpuUnavailable`].
    ///
    /// [`Error::PreparedResourceLimit`]: crate::error::Error::PreparedResourceLimit
    /// [`Error::PreparedResourceOverflow`]: crate::error::Error::PreparedResourceOverflow
    /// [`Error::GpuBackpressure`]: crate::error::Error::GpuBackpressure
    /// [`Error::GpuUnavailable`]: crate::error::Error::GpuUnavailable
    pub(crate) fn admit_seed_scratch(
        &mut self,
        width: u32,
        height: u32,
        format: wgpu::TextureFormat,
    ) -> crate::error::Result<()> {
        if self.layer_texture_pool.holds_idle(width, height, format) {
            return Ok(());
        }
        let bytes = texture_pool::TextureDesc {
            width: width.max(1),
            height: height.max(1),
            format,
        }
        .size_bytes();
        self.memory.admit("multisample seed scratch bytes", bytes)?;
        self.reserve_prepared(crate::device::domain::PreparedCost::objects(2))
    }

    /// Tallies one texture created on the frame path.
    pub(crate) fn count_texture_creation(&mut self) {
        self.texture_creations = self.texture_creations.saturating_add(1);
    }

    /// Tallies one bind group created on the frame path.
    pub(crate) fn count_bind_group_creation(&mut self) {
        self.bind_group_creations = self.bind_group_creations.saturating_add(1);
    }

    /// The textures created for the frame since the last call, which a frame
    /// reports as `GpuWork::texture_creations`.
    pub(crate) fn take_texture_creations(&mut self) -> u64 {
        std::mem::take(&mut self.texture_creations)
            .saturating_add(self.layer_texture_pool.take_creations())
            .saturating_add(self.sample_attachments.take_creations())
            .saturating_add(self.texture_cache.take_creations())
            .saturating_add(self.external_texture_registry.take_creations())
            .saturating_add(self.luts.take_creations())
            .saturating_add(self.scene3d.take_texture_creations())
            .saturating_add(self.scene_images.take_creations())
    }

    /// The bind groups created for the frame since the last call, which a
    /// frame reports as `GpuWork::bind_group_creations`.
    pub(crate) fn take_bind_group_creations(&mut self) -> u64 {
        std::mem::take(&mut self.bind_group_creations)
            .saturating_add(self.uniform_pool.take_bind_group_creations())
            .saturating_add(self.scene3d.take_bind_group_creations())
    }

    /// Bytes written to the buffer pool and the uniform ring since the last
    /// call, reported as part of `GpuWork::uploaded_bytes` (ADR-0466 §3).
    pub(crate) fn take_uploaded_bytes(&mut self) -> u64 {
        self.buffer_pool
            .take_uploaded_bytes()
            .saturating_add(self.uniform_pool.take_uploaded_bytes())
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

    /// Split-borrow the frame graph beside the `UniformPool` and the pass
    /// scopes its passes write through.
    pub(crate) fn frame_graph_parts_mut(
        &mut self,
    ) -> (
        &crate::graph::FrameGraph,
        &mut UniformPool,
        &mut crate::device::timestamps::PassScopeSeat,
    ) {
        (
            &self.frame_graph,
            &mut self.uniform_pool,
            &mut self.pass_scopes,
        )
    }

    /// Lowers `items` onto the frame graph and binds its transients from the
    /// layer pool (ADR-0429), adding the time it took to the frame's `lower`
    /// phase.
    pub(crate) fn lower_frame(
        &mut self,
        items: &mut [crate::record::command_ir::DrawItem],
        root: crate::graph::frame::FrameAttachment,
        format: wgpu::TextureFormat,
        max_extent: u32,
    ) -> Result<(), crate::graph::compile::CompileError> {
        let _phase = crate::frame::phases::Phase::Lower.span().entered();
        let started = web_time::Instant::now();
        let lowered = self.frame_graph.lower(
            items,
            root,
            format,
            max_extent,
            &mut self.layer_texture_pool,
        );
        self.content_phases.lower(started.elapsed());
        lowered
    }

    /// What the frame's content spent recording and lowering since the last
    /// take.
    pub(crate) fn content_phases_mut(&mut self) -> &mut crate::frame::phases::ContentPhases {
        &mut self.content_phases
    }

    /// Returns the frame graph's bound textures to the layer pool.
    pub(crate) fn release_frame_graph(&mut self) {
        self.frame_graph.release(&mut self.layer_texture_pool);
    }

    /// Fetch or upload the GPU texture for `lut` (bounded at `32` LRU entries),
    /// returning a split borrow alongside `uniform_pool` and the pass scopes.
    pub(crate) fn lut_and_pools_mut(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        lut: &flui_painting::paint::ColorLut,
    ) -> (
        &crate::filters::lut::CachedLutGpu,
        &mut UniformPool,
        &mut crate::device::timestamps::PassScopeSeat,
    ) {
        (
            self.luts.get_or_upload(device, queue, lut),
            &mut self.uniform_pool,
            &mut self.pass_scopes,
        )
    }

    /// The ledger and the holders these resources keep, borrowed apart so the
    /// painter's memory pass runs the ledger's one order over them and its
    /// own holders together (ADR-0461).
    pub(crate) fn memory_holders(
        &mut self,
    ) -> (
        &mut memory::MemoryLedger,
        [&mut dyn memory::MemoryHolder; 9],
    ) {
        (
            &mut self.memory,
            [
                &mut self.layer_texture_pool,
                &mut self.sample_attachments,
                &mut self.buffer_pool,
                &mut self.uniform_pool,
                &mut self.texture_cache,
                &mut self.external_texture_registry,
                &mut self.luts,
                &mut self.scene3d,
                &mut self.scene_images,
            ],
        )
    }

    /// The frame ended: every texture the layer pool lent it is back or gone,
    /// and no pass holds a multisample attachment.
    pub(crate) fn end_frame_loans(&mut self) {
        self.layer_texture_pool.end_frame();
        self.sample_attachments.end_frame();
    }

    /// Lets the 3D scenes' scratch go, under critical memory pressure.
    pub(crate) fn release_scene3d_scratch(&mut self) {
        self.scene3d.release_scratch();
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
            usize::try_from(self.layer_texture_pool.idle_bytes()).unwrap_or(usize::MAX),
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

    pub(crate) fn scene_images_mut(&mut self) -> &mut crate::scene3d::SceneImageHolder {
        &mut self.scene_images
    }

    /// The seat of the pass scopes the drawing slot's ring lends a frame.
    pub(crate) fn pass_scopes_mut(&mut self) -> &mut crate::device::timestamps::PassScopeSeat {
        &mut self.pass_scopes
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
