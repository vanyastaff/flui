//! Texture pooling for offscreen rendering.
//!
//! Manages GPU texture allocation and reuse across offscreen passes. Textures
//! are created via `wgpu::Device` and returned explicitly through
//! [`TexturePool::release`] without locks or background return queues.
//!
//! The pool is a holder of the memory ledger (ADR-0461): the textures lent
//! to the open frame are its pinned bytes, the idle ones its transient bytes,
//! each idle texture aged by the draw that returned it. A texture the pool
//! drops, evicted or pushed out by a full pool, may still be read by work
//! already submitted: its bytes are retired, not released.

use std::sync::Arc;

use flui_foundation::MemoryHolderKind;

use crate::resources::memory::{
    DrawTick, DroppedBytes, Evicted, HolderReport, MemoryClass, MemoryHolder,
};

/// The draws an idle pooled texture may sit unused before the memory pass
/// evicts it, matching `UniformPool`'s idle window.
pub(crate) const IDLE_EVICTION_DRAWS: u64 = 120;

/// Texture descriptor key for matching pooled textures
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct TextureDesc {
    /// Width in pixels
    pub(crate) width: u32,
    /// Height in pixels
    pub(crate) height: u32,
    /// wgpu texture format
    pub(crate) format: wgpu::TextureFormat,
    /// Sample count (`1` for single-sample offscreens, `4` for MSAA content targets).
    pub(crate) sample_count: u32,
    /// Whether `TextureUsages::TRANSIENT_ATTACHMENT` is set (tile memory only, ADR-0454 §3).
    pub(crate) transient: bool,
}

impl TextureDesc {
    /// The texture's bytes: every sample of every texel. A transient
    /// attachment counts its samples too, though a tile-based GPU may back
    /// them with no memory.
    pub(crate) fn size_bytes(&self) -> u64 {
        let bpp = u64::from(self.format.block_copy_size(None).unwrap_or(4));
        u64::from(self.width) * u64::from(self.height) * bpp * u64::from(self.sample_count)
    }
}

/// GPU texture with its view, managed by the pool
///
/// Holds ownership of a `wgpu::Texture` and a default `wgpu::TextureView`.
/// These are moved in and out of the pool — never cloned.
pub(crate) struct GpuTexture {
    /// The actual GPU texture
    pub(crate) texture: wgpu::Texture,
    /// Default texture view (created at allocation time)
    pub(crate) view: wgpu::TextureView,
    /// Descriptor used to create this texture (for matching)
    pub(crate) desc: TextureDesc,
}

// wgpu::Texture does not implement Debug
impl std::fmt::Debug for GpuTexture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GpuTexture")
            .field("desc", &self.desc)
            .finish_non_exhaustive()
    }
}

/// Owned handle to a pooled offscreen GPU texture.
///
/// Callers return finished handles via [`TexturePool::release`]. Dropping a
/// handle without calling `release` frees the underlying GPU texture directly.
pub(crate) struct PooledTexture {
    gpu_texture: GpuTexture,
}

impl std::fmt::Debug for PooledTexture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PooledTexture")
            .field("desc", &self.gpu_texture.desc)
            .finish_non_exhaustive()
    }
}

impl PooledTexture {
    /// Get width in pixels
    pub(crate) fn width(&self) -> u32 {
        self.gpu_texture.desc.width
    }

    /// Get height in pixels
    pub(crate) fn height(&self) -> u32 {
        self.gpu_texture.desc.height
    }

    /// Get the underlying wgpu texture
    pub(crate) fn texture(&self) -> &wgpu::Texture {
        &self.gpu_texture.texture
    }

    /// Get the default texture view
    pub(crate) fn view(&self) -> &wgpu::TextureView {
        &self.gpu_texture.view
    }
}

/// Idle pooled texture tagged with the draw that returned it to the pool.
struct IdleTexture {
    texture: GpuTexture,
    returned: DrawTick,
}

/// Internal texture pool state
struct TexturePoolInner {
    /// Available (idle) textures, the least recently returned first.
    available: Vec<IdleTexture>,
    /// Maximum number of idle textures to keep in the pool
    max_pool_size: usize,
    /// Total memory used by idle textures currently in `available` (bytes)
    idle_memory_bytes: u64,
    /// The bytes of the textures lent out since the last [`TexturePool::end_frame`].
    lent_bytes: u64,
    /// The draw the pool serves now.
    now: DrawTick,
    /// The idle textures dropped since the last report.
    dropped: DroppedBytes,
}

// Manual Debug because GpuTexture uses manual Debug
impl std::fmt::Debug for TexturePoolInner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TexturePoolInner")
            .field("available_count", &self.available.len())
            .field("max_pool_size", &self.max_pool_size)
            .field("idle_memory_bytes", &self.idle_memory_bytes)
            .field("lent_bytes", &self.lent_bytes)
            .field("now", &self.now)
            .finish_non_exhaustive()
    }
}

impl TexturePoolInner {
    fn new(max_pool_size: usize) -> Self {
        Self {
            available: Vec::new(),
            max_pool_size,
            idle_memory_bytes: 0,
            lent_bytes: 0,
            now: DrawTick::default(),
            dropped: DroppedBytes::default(),
        }
    }

    /// Try to find and remove a matching texture from the available pool
    fn take_matching(&mut self, desc: &TextureDesc) -> Option<GpuTexture> {
        if let Some(idx) = self.available.iter().position(|t| t.texture.desc == *desc) {
            tracing::trace!("Texture pool hit: {:?}", desc);
            let tex = self.available.remove(idx).texture;
            self.idle_memory_bytes = self.idle_memory_bytes.saturating_sub(tex.desc.size_bytes());
            Some(tex)
        } else {
            None
        }
    }

    /// Return a texture to the pool for future reuse
    fn return_texture(&mut self, gpu_tex: GpuTexture) {
        let incoming_bytes = gpu_tex.desc.size_bytes();
        self.lent_bytes = self.lent_bytes.saturating_sub(incoming_bytes);
        if self.max_pool_size == 0 {
            tracing::trace!("Texture pool discarding: {:?}", gpu_tex.desc);
            self.dropped.add(MemoryClass::Transient, incoming_bytes);
            return;
        }
        if self.available.len() >= self.max_pool_size {
            // The front is the least recently returned idle allocation.
            // Admit the new descriptor so a resized working set can warm
            // up instead of allocating forever behind obsolete textures.
            let retired = self.available.remove(0);
            let bytes = retired.texture.desc.size_bytes();
            self.idle_memory_bytes = self.idle_memory_bytes.saturating_sub(bytes);
            self.dropped.add(MemoryClass::Transient, bytes);
        }
        tracing::trace!("Texture returned to pool: {:?}", gpu_tex.desc);
        self.idle_memory_bytes = self.idle_memory_bytes.saturating_add(incoming_bytes);
        self.available.push(IdleTexture {
            texture: gpu_tex,
            returned: self.now,
        });
    }

    /// Drops idle textures returned before `before`, the oldest first,
    /// until `need` bytes are gone.
    fn evict(&mut self, before: DrawTick, need: u64) -> u64 {
        let mut freed = 0u64;
        while freed < need
            && let Some(oldest) = self.available.first()
            && oldest.returned < before
        {
            let retired = self.available.remove(0);
            let bytes = retired.texture.desc.size_bytes();
            freed = freed.saturating_add(bytes);
            self.idle_memory_bytes = self.idle_memory_bytes.saturating_sub(bytes);
            self.dropped.add(MemoryClass::Transient, bytes);
        }
        if self.available.is_empty() {
            self.available.shrink_to_fit();
        }
        freed
    }
}

/// Single-mutator offscreen texture pool (`Send`-only, zero locks).
///
/// Textures are created with `RENDER_ATTACHMENT | TEXTURE_BINDING | COPY_SRC | COPY_DST`
/// usage flags and returned explicitly via [`Self::release`].
// `missing_debug_implementations` is a crate-level `#[expect]`: these types
// hold `wgpu` handles, whose lack of `Debug` is the whole reason it exists.
pub(crate) struct TexturePool {
    inventory: TexturePoolInner,
    device: Arc<wgpu::Device>,
}

impl TexturePool {
    /// Create texture pool with specific max pool size for idle textures
    pub(crate) fn with_capacity(device: Arc<wgpu::Device>, max_pool_size: usize) -> Self {
        Self {
            inventory: TexturePoolInner::new(max_pool_size),
            device,
        }
    }

    /// Acquire a single-sample texture from the pool (or create a new one).
    ///
    /// Call [`Self::release`] when the pass finishes reading from the texture.
    #[must_use]
    pub(crate) fn acquire(
        &mut self,
        width: u32,
        height: u32,
        format: wgpu::TextureFormat,
    ) -> PooledTexture {
        self.acquire_with(width, height, format, 1, false)
    }

    /// Acquire a 4x MSAA render-attachment texture from the pool (ADR-0454 §2).
    ///
    /// When `transient` is true, sets `TextureUsages::TRANSIENT_ATTACHMENT` so
    /// tile-based GPUs keep samples in tile memory without allocating backing
    /// RAM (ADR-0454 §3).
    #[must_use]
    pub(crate) fn acquire_msaa(
        &mut self,
        width: u32,
        height: u32,
        format: wgpu::TextureFormat,
        transient: bool,
    ) -> PooledTexture {
        self.acquire_with(width, height, format, 4, transient)
    }

    #[must_use]
    fn acquire_with(
        &mut self,
        width: u32,
        height: u32,
        format: wgpu::TextureFormat,
        sample_count: u32,
        transient: bool,
    ) -> PooledTexture {
        let desc = TextureDesc {
            width: width.max(1),
            height: height.max(1),
            format,
            sample_count,
            transient,
        };

        self.inventory.lent_bytes = self.inventory.lent_bytes.saturating_add(desc.size_bytes());
        // Try to reuse an existing texture
        let gpu_texture = if let Some(existing) = self.inventory.take_matching(&desc) {
            existing
        } else {
            // Create a new GPU texture
            let gpu_tex = self.create_gpu_texture(&desc);
            tracing::trace!(
                "Created new texture: {:?} (idle: {} KB)",
                desc,
                self.inventory.idle_memory_bytes / 1024
            );
            gpu_tex
        };

        PooledTexture { gpu_texture }
    }

    /// Return a finished [`PooledTexture`] to the idle inventory, which keeps
    /// at most its slot count: a full inventory drops its least recently
    /// returned texture. The memory ledger bounds the bytes.
    pub(crate) fn release(&mut self, tex: PooledTexture) {
        self.inventory.return_texture(tex.gpu_texture);
    }

    /// Create a GPU texture matching the given descriptor
    fn create_gpu_texture(&self, desc: &TextureDesc) -> GpuTexture {
        let usage = if desc.sample_count > 1 {
            let mut u = wgpu::TextureUsages::RENDER_ATTACHMENT;
            if desc.transient {
                u |= wgpu::TextureUsages::TRANSIENT_ATTACHMENT;
            }
            u
        } else {
            wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::COPY_DST
        };
        let wgpu_desc = wgpu::TextureDescriptor {
            label: Some(if desc.sample_count > 1 {
                "TexturePool MSAA Attachment"
            } else {
                "TexturePool Offscreen"
            }),
            size: wgpu::Extent3d {
                width: desc.width,
                height: desc.height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: desc.sample_count,
            dimension: wgpu::TextureDimension::D2,
            format: desc.format,
            usage,
            view_formats: &[],
            texture_binding_view_dimension: None,
        };

        let texture = self.device.create_texture(&wgpu_desc);
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());

        GpuTexture {
            texture,
            view,
            desc: *desc,
        }
    }

    /// The frame ended: every texture it did not hand back went with it.
    pub(crate) fn end_frame(&mut self) {
        self.inventory.lent_bytes = 0;
    }

    /// Idle GPU bytes currently retained by the pool.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn idle_bytes(&self) -> u64 {
        self.inventory.idle_memory_bytes
    }
}

impl MemoryHolder for TexturePool {
    fn report(&mut self, report: &mut HolderReport<'_>) {
        let inventory = &mut self.inventory;
        let kind = MemoryHolderKind::LayerTextures;
        report.held(kind, MemoryClass::Transient, inventory.idle_memory_bytes);
        report.held(kind, MemoryClass::Pinned, inventory.lent_bytes);
        report.dropped(kind, &mut inventory.dropped);
    }

    fn begin_draw(&mut self, now: DrawTick) {
        self.inventory.now = now;
    }

    fn oldest(&self, class: MemoryClass, now: DrawTick) -> Option<DrawTick> {
        if class != MemoryClass::Transient {
            return None;
        }
        self.inventory
            .available
            .first()
            .map(|idle| idle.returned)
            .filter(|returned| *returned < now)
    }

    fn evict_oldest(&mut self, class: MemoryClass, before: DrawTick, need: u64) -> Evicted {
        if class != MemoryClass::Transient {
            return Evicted::default();
        }
        let bytes = self.inventory.evict(before, need);
        Evicted {
            bytes,
            invalidates: false,
        }
    }

    fn max_age(&self, class: MemoryClass) -> Option<u64> {
        (class == MemoryClass::Transient).then_some(IDLE_EVICTION_DRAWS)
    }
}

#[cfg(all(test, feature = "testing"))]
mod tests {
    use super::*;

    use crate::{device::domain::SubmissionSerial, resources::memory::MemoryLedger};

    #[test]
    fn idle_textures_are_transient_and_lent_ones_pinned() {
        let device = crate::tests::support::noop_device();
        let mut pool = TexturePool::with_capacity(device, 32);
        let ledger = &mut MemoryLedger::default();
        let lent = pool.acquire(64, 64, wgpu::TextureFormat::Rgba8Unorm);
        let memory = ledger.measure(&mut [&mut pool]);
        assert_eq!((memory.pinned, memory.transient), (64 * 64 * 4, 0));
        pool.release(lent);
        let memory = ledger.measure(&mut [&mut pool]);
        assert_eq!((memory.pinned, memory.transient), (0, 64 * 64 * 4));
    }

    #[test]
    fn idle_textures_evict_after_idle_eviction_draws() {
        let device = crate::tests::support::noop_device();
        let mut pool = TexturePool::with_capacity(device, 8);
        let ledger = &mut MemoryLedger::default();
        let tex = pool.acquire(256, 256, wgpu::TextureFormat::Rgba8Unorm);
        pool.release(tex);
        for _ in 0..IDLE_EVICTION_DRAWS {
            ledger.advance_tick();
            crate::resources::memory::evict_aged(ledger, &mut [&mut pool]);
            assert_eq!(pool.idle_bytes(), 256 * 256 * 4);
        }
        ledger.advance_tick();
        crate::resources::memory::evict_aged(ledger, &mut [&mut pool]);
        assert_eq!(pool.idle_bytes(), 0);
        ledger.sweep(SubmissionSerial::default(), SubmissionSerial::default());
        assert_eq!(ledger.measure(&mut [&mut pool]).transient, 0);
    }

    /// A pooled texture the pool drops, evicted or pushed out by a full
    /// pool, stays counted until the submission that may read it completes.
    ///
    /// Red-check: drop the `dropped.add` in `evict` or in `return_texture`,
    /// and the transient class reads 0 while submission 4 is in flight.
    #[test]
    fn a_dropped_pool_texture_stays_counted_until_its_submission_completes() {
        let device = crate::tests::support::noop_device();
        let bytes = 64 * 64 * 4;
        for (row, drop_it) in [
            (
                "evicted",
                (|pool: &mut TexturePool| {
                    let _ = pool.inventory.evict(DrawTick::default().next(), u64::MAX);
                }) as fn(&mut TexturePool),
            ),
            ("pushed out by a full pool", |pool| {
                let other = pool.acquire(32, 32, wgpu::TextureFormat::Rgba8Unorm);
                pool.release(other);
            }),
        ] {
            let mut pool = TexturePool::with_capacity(device.clone(), 1);
            let ledger = &mut MemoryLedger::default();
            ledger.sweep(SubmissionSerial::default(), SubmissionSerial::new(4));
            let lent = pool.acquire(64, 64, wgpu::TextureFormat::Rgba8Unorm);
            pool.release(lent);
            drop_it(&mut pool);
            let held = pool.idle_bytes();
            assert_eq!(
                ledger.measure(&mut [&mut pool]).transient,
                held + bytes,
                "{row}: the dropped texture is counted while submission 4 may read it"
            );
            ledger.sweep(SubmissionSerial::new(4), SubmissionSerial::new(4));
            assert_eq!(ledger.measure(&mut [&mut pool]).transient, held, "{row}");
        }
    }
}
