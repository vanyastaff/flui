//! What a painter keeps on the device, and the book that counts it.
//!
//! [`GpuResources`] owns the pools and caches behind [`crate::painter::FramePainter`]: the image
//! cache, the pool of offscreen textures, the attachments of one pass, the vertex, index and uniform
//! buffers, the external textures of the slot being drawn, and the [`memory::MemoryLedger`] each of
//! them charges (ADR-0461). The glyph atlas, the path cache and the replay's caches are of the same
//! kind and belong to the modules that fill them.
//!
//! A pool is reached through an accessor of its own; a caller that needs two at once asks for the pair
//! ([`GpuResources::texture_cache_and_memory_mut`], [`GpuResources::layer_pool_and_phases_mut`]). At
//! the end of a turn the painter's memory pass runs over [`GpuResources::memory_holders`].

mod atlas;
pub(crate) mod buffer_pool;
pub(crate) mod external_textures;
pub(crate) mod generation;
pub(crate) mod glyph_atlas;
pub(crate) mod glyph_coverage;
pub(crate) mod image_range;
pub(crate) mod memory;
pub(crate) mod mipmap;
pub(crate) mod pass_attachments;
pub(crate) mod recency;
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

    /// The offscreen textures of layers, filters, blends and masks. A `PooledTexture`
    /// goes back to it as the handle drops.
    layer_texture_pool: TexturePool,

    /// The attachments one pass alone touches (ADR-0542 §2), a holder of `memory`.
    pass_attachments: pass_attachments::PassAttachments,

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

    /// What the frame's content spent recording and lowering, taken by the
    /// frame protocol after its content step (ADR-0459 §2).
    content_phases: crate::device::phases::ContentPhases,

    /// The work the clip masks of the frame took so far.
    frame_clip_work: usize,
    /// Cumulative per-frame offscreen filter sampling work (reset each frame).
    frame_effect_work: usize,
    /// Frame-path bind groups created outside a sub-pool's own counter.
    bind_group_creations: u64,
    /// Image shader or fragment program draws refused because a referenced
    /// image could not be loaded by the texture cache (ADR-0467 §1, §3).
    shader_images_missing: u64,
}

impl GpuResources {
    /// The most work the clip masks of a frame may take
    /// (`replay::clip_mask::tiles`): a quarter of a second of a 2.1 GHz core,
    /// give or take a half, and 128 MiB of edges laid out.
    const CLIP_WORK: usize = 1 << 26;

    /// The resource managers of a test, whose image cache finds its pipelines
    /// in the device's table, outside the driver's cache.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn new(domain: Arc<crate::device::domain::DeviceDomain>) -> Self {
        let source =
            crate::device::pipeline_device::PipelineSource::new(None, domain.pipeline_table());
        Self::with_source(domain, source)
    }

    /// The resources of a painter over `domain`; the image cache finds the
    /// pipelines that draw mip levels through `source`.
    pub(crate) fn with_source(
        domain: Arc<crate::device::domain::DeviceDomain>,
        source: crate::device::pipeline_device::PipelineSource,
    ) -> Self {
        let mipmaps = mipmap::GpuMipmapGenerator::new(domain.device(), source);
        let device = Arc::clone(domain.device());
        let queue = Arc::clone(domain.queue());
        let buffer_pool = BufferPool::new(Arc::clone(&device));
        // Built before `texture_cache` consumes `queue` (and `layer_texture_pool`
        // consumes `device`): the uniform pool keeps its own `Arc` clones.
        let uniform_pool = UniformPool::new(device.clone(), queue.clone());
        let memory = memory::MemoryLedger::on(&device, None);
        let texture_cache = TextureCache::new(device.clone(), queue, mipmaps);
        let external_texture_registry = ExternalTextureRegistry::new(&domain);
        let pass_attachments = pass_attachments::PassAttachments::new(Arc::clone(&device));
        let layer_texture_pool = TexturePool::with_capacity(device, texture_pool::MAX_IDLE);

        Self {
            domain,
            memory,
            prepared: Vec::new(),
            prepared_epoch: Some(0),
            pending_external_leases: Vec::new(),
            buffer_pool,
            texture_cache,
            layer_texture_pool,
            pass_attachments,
            external_texture_registry,
            uniform_pool,
            content_phases: crate::device::phases::ContentPhases::default(),
            frame_clip_work: 0,
            frame_effect_work: 0,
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

    /// The work the clip masks of the active frame may still take.
    pub(crate) const fn clip_work_left(&self) -> usize {
        Self::CLIP_WORK.saturating_sub(self.frame_clip_work)
    }

    /// Charges the active frame with the work a clip mask took, which
    /// [`Self::clip_work_left`] allowed.
    pub(crate) const fn charge_clip_work(&mut self, work: usize) {
        self.frame_clip_work = self.frame_clip_work.saturating_add(work);
    }

    /// The work the clip masks of the active frame took so far.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) const fn frame_clip_work(&self) -> usize {
        self.frame_clip_work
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

    /// Admits a filter chain of `work` and `subpasses`, and `held_objects` the
    /// chain's caller keeps beside its passes (a backdrop's copy). Its targets
    /// are loans of the layer pool, which the memory ledger counts.
    pub(crate) fn admit_filter_chain(
        &mut self,
        work: usize,
        subpasses: usize,
        held_objects: usize,
    ) -> crate::error::Result<()> {
        let overflow = || crate::error::Error::PreparedResourceOverflow;
        self.admit_effect_work(work)?;
        let objects = subpasses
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

    pub(crate) fn take_external_leases(
        &mut self,
    ) -> Vec<crate::device::domain::SubmittedKeepAlive> {
        self.pending_external_leases
            .drain(..)
            .map(Into::into)
            .collect()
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

    /// The pool of offscreen textures, to take one from it.
    pub(crate) fn layer_texture_pool_mut(&mut self) -> &mut TexturePool {
        &mut self.layer_texture_pool
    }

    /// The attachments of `width` by `height` at `samples` for the passes
    /// opening now, one for each of `formats`, all or none (ADR-0454 §3,
    /// ADR-0481 §3): those the cache holds, and those it creates once the
    /// memory ledger admits their bytes together under the hard limit.
    pub(crate) fn take_pass_attachments<const N: usize>(
        &mut self,
        width: u32,
        height: u32,
        formats: [wgpu::TextureFormat; N],
        samples: crate::device::samples::Samples,
    ) -> Result<[wgpu::TextureView; N], pass_attachments::AttachmentRefused> {
        self.pass_attachments
            .take(&mut self.memory, width, height, formats, samples)
    }

    /// An attachment of a pass whose draws have another route, refused where it
    /// does not fit and never the reason a request of the frame that makes it is
    /// ([`pass_attachments::PassAttachments::take_spare`]).
    pub(crate) fn take_spare_attachment(
        &mut self,
        (width, height): (u32, u32),
        format: wgpu::TextureFormat,
        samples: crate::device::samples::Samples,
    ) -> Result<wgpu::TextureView, pass_attachments::AttachmentRefused> {
        self.pass_attachments
            .take_spare(&mut self.memory, width, height, format, samples)
    }

    /// The attachments one pass alone touches.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn pass_attachments(&self) -> &pass_attachments::PassAttachments {
        &self.pass_attachments
    }

    /// Exclusive access to the memory ledger for tests.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn memory_ledger_mut(&mut self) -> &mut memory::MemoryLedger {
        &mut self.memory
    }

    /// What a four-sample pass takes that a one-sample pass does not (ADR-0551
    /// §1), all or none: its attachments, one for each of `formats`
    /// ([`Self::take_pass_attachments`]), and room for the single-sample
    /// `scratches` it is seeded from and resolves into, for as many as the
    /// layer pool holds no idle texture and so creates. The ledger's hard
    /// limit, and the device's objects for the scratches, answer for the whole
    /// at once, so a refusal takes nothing and the pass draws at one sample.
    ///
    /// # Errors
    ///
    /// [`Error::PreparedResourceOverflow`], and the device domain's
    /// [`Error::GpuBackpressure`] and [`Error::DeviceLost`].
    ///
    /// [`Error::PreparedResourceOverflow`]: crate::error::Error::PreparedResourceOverflow
    /// [`Error::GpuBackpressure`]: crate::error::Error::GpuBackpressure
    /// [`Error::DeviceLost`]: crate::error::Error::DeviceLost
    pub(crate) fn take_four_samples<const N: usize>(
        &mut self,
        (width, height): (u32, u32),
        formats: [wgpu::TextureFormat; N],
        scratches: pass_attachments::SampleScratches,
    ) -> crate::error::Result<Result<[wgpu::TextureView; N], pass_attachments::AttachmentRefused>>
    {
        use crate::{device::samples::Samples, error::Error};

        let idle = self
            .layer_texture_pool
            .idle_count(width, height, scratches.format);
        let created = scratches.count.saturating_sub(idle);
        let scratch_bytes = texture_pool::TextureDesc {
            width: width.max(1),
            height: height.max(1),
            format: scratches.format,
        }
        .size_bytes()
        .saturating_mul(created as u64);
        if let Err(refused) = self.pass_attachments.room_for(
            &self.memory,
            (width, height),
            formats,
            Samples::Four,
            scratch_bytes,
        ) {
            return Ok(Err(refused));
        }
        if created > 0 {
            // A texture and its view each.
            match self.reserve_prepared(crate::device::domain::PreparedCost::objects(2 * created)) {
                Ok(()) => {}
                Err(Error::PreparedResourceLimit {
                    requested, limit, ..
                }) => {
                    return Ok(Err(pass_attachments::AttachmentRefused {
                        requested: requested as u64,
                        limit: limit as u64,
                    }));
                }
                Err(error) => return Err(error),
            }
            self.memory
                .admit("multisample scratch bytes", scratch_bytes)?;
        }
        Ok(self.take_pass_attachments(width, height, formats, Samples::Four))
    }

    /// Tallies one bind group created on the frame path.
    pub(crate) fn count_bind_group_creation(&mut self) {
        self.bind_group_creations = self.bind_group_creations.saturating_add(1);
    }

    /// The textures created for the frame since the last call, which a frame
    /// reports as `GpuWork::texture_creations`.
    pub(crate) fn take_texture_creations(&mut self) -> u64 {
        self.layer_texture_pool
            .take_creations()
            .saturating_add(self.pass_attachments.take_creations())
            .saturating_add(self.texture_cache.take_creations())
            .saturating_add(self.external_texture_registry.take_creations())
    }

    /// The bind groups created for the frame since the last call, which a
    /// frame reports as `GpuWork::bind_group_creations`.
    pub(crate) fn take_bind_group_creations(&mut self) -> u64 {
        std::mem::take(&mut self.bind_group_creations)
            .saturating_add(self.uniform_pool.take_bind_group_creations())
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

    /// Split-borrow the layer pool beside the frame's content phases for
    /// `ReplayResources::lower_frame`.
    pub(crate) fn layer_pool_and_phases_mut(
        &mut self,
    ) -> (&mut TexturePool, &mut crate::device::phases::ContentPhases) {
        (&mut self.layer_texture_pool, &mut self.content_phases)
    }

    /// What the frame's content spent recording and lowering since the last
    /// take.
    pub(crate) fn content_phases_mut(&mut self) -> &mut crate::device::phases::ContentPhases {
        &mut self.content_phases
    }

    /// The ledger and the holders these resources keep, borrowed apart so the
    /// painter's memory pass runs the ledger's one order over them and its
    /// own holders together (ADR-0461).
    pub(crate) fn memory_holders(
        &mut self,
    ) -> (
        &mut memory::MemoryLedger,
        [&mut dyn memory::MemoryHolder; 6],
    ) {
        (
            &mut self.memory,
            [
                &mut self.layer_texture_pool,
                &mut self.pass_attachments,
                &mut self.buffer_pool,
                &mut self.uniform_pool,
                &mut self.texture_cache,
                &mut self.external_texture_registry,
            ],
        )
    }

    /// The frame ended: no pass holds an attachment.
    pub(crate) fn end_pass_attachments(&mut self) {
        self.pass_attachments.end_frame();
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
