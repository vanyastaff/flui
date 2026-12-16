//! Texture pooling for offscreen rendering.
//!
//! Manages GPU texture allocation and reuse across offscreen passes. Textures
//! are created via `wgpu::Device` and returned explicitly through
//! [`TexturePool::release`] without locks or background return queues.

use std::sync::Arc;

use flui_foundation::memory::MemoryPressureLevel;

/// Maximum idle GPU memory retained by [`TexturePool`] before older attachments
/// are evicted (64 MiB).
pub(crate) const DEFAULT_IDLE_BUDGET_BYTES: usize = 64 * 1024 * 1024;

/// Number of completed frames an unused pooled texture may sit idle before
/// [`TexturePool::end_frame`] evicts it, matching `UniformPool`'s idle window.
pub(crate) const IDLE_EVICTION_FRAMES: u64 = 120;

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
    /// Get total size in bytes (approximate)
    pub(crate) fn size_bytes(&self) -> usize {
        let bpp = self.format.block_copy_size(None).unwrap_or(4) as usize;
        (self.width as usize) * (self.height as usize) * bpp * (self.sample_count as usize)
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

/// Idle pooled texture tagged with the frame it was returned to the pool.
struct IdleTexture {
    texture: GpuTexture,
    last_used_frame: u64,
}

/// Internal texture pool state
struct TexturePoolInner {
    /// Available (idle) textures keyed by descriptor
    available: Vec<IdleTexture>,
    /// Maximum number of idle textures to keep in the pool
    max_pool_size: usize,
    /// Maximum byte footprint of idle textures kept in `available`
    max_idle_bytes: usize,
    /// Total memory used by idle textures currently in `available` (bytes)
    idle_memory_bytes: usize,
    /// Monotonic frame counter advanced by [`TexturePool::end_frame`]
    current_frame: u64,
}

// Manual Debug because GpuTexture uses manual Debug
impl std::fmt::Debug for TexturePoolInner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TexturePoolInner")
            .field("available_count", &self.available.len())
            .field("max_pool_size", &self.max_pool_size)
            .field("max_idle_bytes", &self.max_idle_bytes)
            .field("idle_memory_bytes", &self.idle_memory_bytes)
            .field("current_frame", &self.current_frame)
            .finish()
    }
}

impl TexturePoolInner {
    fn new(max_pool_size: usize) -> Self {
        Self {
            available: Vec::new(),
            max_pool_size,
            max_idle_bytes: DEFAULT_IDLE_BUDGET_BYTES,
            idle_memory_bytes: 0,
            current_frame: 0,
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

    fn drop_retired(&mut self, retired: IdleTexture) {
        let bytes = retired.texture.desc.size_bytes();
        drop(retired);
        self.idle_memory_bytes = self.idle_memory_bytes.saturating_sub(bytes);
    }

    /// Return a texture to the pool for future reuse
    fn return_texture(&mut self, gpu_tex: GpuTexture) {
        let incoming_bytes = gpu_tex.desc.size_bytes();
        if self.max_pool_size > 0 && incoming_bytes <= self.max_idle_bytes {
            while (!self.available.is_empty())
                && (self.available.len() >= self.max_pool_size
                    || self.idle_memory_bytes.saturating_add(incoming_bytes) > self.max_idle_bytes)
            {
                // The front is the least recently returned idle allocation.
                // Admit the new descriptor so a resized working set can warm
                // up instead of allocating forever behind obsolete textures.
                let retired = self.available.remove(0);
                self.drop_retired(retired);
            }
            tracing::trace!("Texture returned to pool: {:?}", gpu_tex.desc);
            self.idle_memory_bytes = self.idle_memory_bytes.saturating_add(incoming_bytes);
            self.available.push(IdleTexture {
                texture: gpu_tex,
                last_used_frame: self.current_frame,
            });
        } else {
            // Pool full or texture exceeds idle byte cap: discard GPU resource.
            tracing::trace!("Texture pool discarding: {:?}", gpu_tex.desc);
        }
    }

    fn trim_to_bytes(&mut self, target_bytes: usize) {
        while !self.available.is_empty() && self.idle_memory_bytes > target_bytes {
            let retired = self.available.remove(0);
            self.drop_retired(retired);
        }
        if target_bytes == 0 {
            self.available.shrink_to_fit();
        }
    }

    fn end_frame(&mut self) {
        self.current_frame = self.current_frame.saturating_add(1);
        let current = self.current_frame;
        let mut evicted_bytes = 0usize;
        self.available.retain(|entry| {
            let keep = current.saturating_sub(entry.last_used_frame) < IDLE_EVICTION_FRAMES;
            if !keep {
                evicted_bytes = evicted_bytes.saturating_add(entry.texture.desc.size_bytes());
            }
            keep
        });
        self.idle_memory_bytes = self.idle_memory_bytes.saturating_sub(evicted_bytes);
        if self.available.is_empty() {
            self.available.shrink_to_fit();
        }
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

    /// Return a finished [`PooledTexture`] to the idle inventory, subject to
    /// slot count and byte budget limits.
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

    /// Advance the frame clock and evict textures that have sat idle for
    /// [`IDLE_EVICTION_FRAMES`] frames.
    pub(crate) fn end_frame(&mut self) {
        self.inventory.end_frame();
    }

    /// Evict idle offscreen textures according to `level`.
    pub(crate) fn reclaim(&mut self, level: MemoryPressureLevel) {
        if level == MemoryPressureLevel::Moderate {
            self.inventory
                .trim_to_bytes(self.inventory.max_idle_bytes / 4);
        } else {
            self.inventory.trim_to_bytes(0);
        }
    }

    /// Idle GPU bytes currently retained by the pool.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn idle_bytes(&self) -> usize {
        self.inventory.idle_memory_bytes
    }
}

#[cfg(all(test, feature = "testing"))]
mod tests {
    use super::*;

    #[test]
    fn idle_budget_caps_retained_bytes_and_reclaim_releases_memory() {
        let device = crate::tests::support::noop_device();
        let mut pool = TexturePool::with_capacity(device, 32);
        // Each 2048x2048 RGBA8 texture is 16 MiB; 5 textures = 80 MiB > 64 MiB idle cap.
        let mut held = Vec::new();
        for _ in 0..5 {
            held.push(pool.acquire(2048, 2048, wgpu::TextureFormat::Rgba8Unorm));
        }
        for tex in held {
            pool.release(tex);
        }
        assert!(
            pool.idle_bytes() <= DEFAULT_IDLE_BUDGET_BYTES,
            "idle bytes {} exceeded budget {}",
            pool.idle_bytes(),
            DEFAULT_IDLE_BUDGET_BYTES
        );
        assert_eq!(pool.idle_bytes(), 4 * 2048 * 2048 * 4);

        pool.reclaim(MemoryPressureLevel::Moderate);
        assert!(pool.idle_bytes() <= DEFAULT_IDLE_BUDGET_BYTES / 4);

        pool.reclaim(MemoryPressureLevel::Critical);
        assert_eq!(pool.idle_bytes(), 0);
    }

    #[test]
    fn idle_textures_evict_after_idle_eviction_frames() {
        let device = crate::tests::support::noop_device();
        let mut pool = TexturePool::with_capacity(device, 8);
        let tex = pool.acquire(256, 256, wgpu::TextureFormat::Rgba8Unorm);
        pool.release(tex);
        assert_eq!(pool.idle_bytes(), 256 * 256 * 4);

        for _ in 0..(IDLE_EVICTION_FRAMES - 1) {
            pool.end_frame();
            assert_eq!(pool.idle_bytes(), 256 * 256 * 4);
        }
        pool.end_frame();
        assert_eq!(pool.idle_bytes(), 0);
    }
}
