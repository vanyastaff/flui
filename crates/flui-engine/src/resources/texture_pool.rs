//! Texture pooling for offscreen rendering
//!
//! Manages GPU texture allocation and reuse to minimize allocation overhead
//! during shader mask rendering. Textures are created via `wgpu::Device` and
//! returned to the pool on drop for reuse.
//!
//! # Ownership shape
//!
//! The pool's inventory is a plain, directly-owned value with no lock on
//! lookup. Return-on-drop uses a shared `Arc<parking_lot::Mutex<Vec<GpuTexture>>>`
//! return queue: dropping a `PooledTexture` pushes its texture into the
//! pre-allocated vector with zero heap allocation, and the pool drains the
//! queue back into its inventory at the top of every `&mut self` operation.

use std::sync::{Arc, Weak};

use flui_foundation::memory::MemoryPressureLevel;
use parking_lot::Mutex;

/// Maximum idle GPU memory retained by [`TexturePool`] before older attachments
/// are evicted (64 MiB).
pub(crate) const DEFAULT_IDLE_BUDGET_BYTES: usize = 64 * 1024 * 1024;

/// Texture descriptor key for matching pooled textures
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct TextureDesc {
    /// Width in pixels
    pub(crate) width: u32,
    /// Height in pixels
    pub(crate) height: u32,
    /// wgpu texture format
    pub(crate) format: wgpu::TextureFormat,
}

impl TextureDesc {
    /// Get total size in bytes (approximate)
    pub(crate) fn size_bytes(&self) -> usize {
        let bpp = self.format.block_copy_size(None).unwrap_or(4) as usize;
        (self.width as usize) * (self.height as usize) * bpp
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

/// Handle to a pooled texture. Returns the texture to the pool on drop.
///
/// Access the underlying GPU texture and view via [`texture()`](Self::texture)
/// and [`view()`](Self::view).
pub(crate) struct PooledTexture {
    /// Inner GPU texture — `Option` so we can `take()` in Drop
    gpu_texture: Option<GpuTexture>,
    /// Weak handle to the pool's return queue for return-on-drop. If the pool
    /// has already dropped, `upgrade()` returns `None` and the GPU texture is
    /// released immediately instead of being queued.
    return_queue: Weak<Mutex<Vec<GpuTexture>>>,
}

// Manual Debug because GpuTexture uses manual Debug; the return queue
// carries no printable state.
impl std::fmt::Debug for PooledTexture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PooledTexture")
            .field("desc", &self.desc())
            .field("has_texture", &self.gpu_texture.is_some())
            .finish_non_exhaustive()
    }
}

impl PooledTexture {
    /// Get texture descriptor
    pub(crate) fn desc(&self) -> &TextureDesc {
        &self
            .gpu_texture
            .as_ref()
            .expect("BUG: PooledTexture gpu_texture is Some until Drop")
            .desc
    }

    /// Get width in pixels
    pub(crate) fn width(&self) -> u32 {
        self.desc().width
    }

    /// Get height in pixels
    pub(crate) fn height(&self) -> u32 {
        self.desc().height
    }

    /// Get the underlying wgpu texture
    pub(crate) fn texture(&self) -> &wgpu::Texture {
        &self
            .gpu_texture
            .as_ref()
            .expect("BUG: PooledTexture gpu_texture is Some until Drop")
            .texture
    }

    /// Get the default texture view
    pub(crate) fn view(&self) -> &wgpu::TextureView {
        &self
            .gpu_texture
            .as_ref()
            .expect("BUG: PooledTexture gpu_texture is Some until Drop")
            .view
    }
}

impl Drop for PooledTexture {
    fn drop(&mut self) {
        if let Some(gpu_tex) = self.gpu_texture.take()
            && let Some(queue) = self.return_queue.upgrade()
        {
            tracing::trace!("Returning texture to pool: {:?}", gpu_tex.desc);
            queue.lock().push(gpu_tex);
        }
    }
}

/// Internal texture pool state
struct TexturePoolInner {
    /// Available (idle) textures keyed by descriptor
    available: Vec<GpuTexture>,
    /// Total number of textures ever allocated (including those currently out)
    total_allocated: usize,
    /// Maximum number of idle textures to keep in the pool
    max_pool_size: usize,
    /// Maximum byte footprint of idle textures kept in `available`
    max_idle_bytes: usize,
    /// Total memory used by idle textures currently in `available` (bytes)
    idle_memory_bytes: usize,
    /// Total memory used by all allocated textures (bytes)
    total_memory_bytes: usize,
}

// Manual Debug because GpuTexture uses manual Debug
impl std::fmt::Debug for TexturePoolInner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TexturePoolInner")
            .field("available_count", &self.available.len())
            .field("total_allocated", &self.total_allocated)
            .field("max_pool_size", &self.max_pool_size)
            .field("max_idle_bytes", &self.max_idle_bytes)
            .field("idle_memory_bytes", &self.idle_memory_bytes)
            .field("total_memory_bytes", &self.total_memory_bytes)
            .finish()
    }
}

impl TexturePoolInner {
    fn new(max_pool_size: usize) -> Self {
        Self {
            available: Vec::new(),
            total_allocated: 0,
            max_pool_size,
            max_idle_bytes: DEFAULT_IDLE_BUDGET_BYTES,
            idle_memory_bytes: 0,
            total_memory_bytes: 0,
        }
    }

    /// Try to find and remove a matching texture from the available pool
    fn take_matching(&mut self, desc: &TextureDesc) -> Option<GpuTexture> {
        if let Some(idx) = self.available.iter().position(|t| t.desc == *desc) {
            tracing::trace!("Texture pool hit: {:?}", desc);
            let tex = self.available.remove(idx);
            self.idle_memory_bytes = self.idle_memory_bytes.saturating_sub(tex.desc.size_bytes());
            Some(tex)
        } else {
            None
        }
    }

    fn drop_retired(&mut self, retired: GpuTexture) {
        let bytes = retired.desc.size_bytes();
        drop(retired);
        self.idle_memory_bytes = self.idle_memory_bytes.saturating_sub(bytes);
        self.total_allocated = self.total_allocated.saturating_sub(1);
        self.total_memory_bytes = self.total_memory_bytes.saturating_sub(bytes);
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
            self.available.push(gpu_tex);
        } else {
            // Pool full or texture exceeds idle byte cap: discard GPU resource.
            self.total_allocated = self.total_allocated.saturating_sub(1);
            self.total_memory_bytes = self.total_memory_bytes.saturating_sub(incoming_bytes);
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
}

/// Texture pool for offscreen rendering — single-mutator, `Send`-only.
///
/// Manages allocation and reuse of GPU textures to minimize overhead.
/// Textures are created via `wgpu::Device::create_texture()` with
/// `RENDER_ATTACHMENT | TEXTURE_BINDING | COPY_SRC` usage flags. The
/// inventory is directly owned (no lock on lookup, see the module doc); dropped
/// [`PooledTexture`]s come home through the return queue, drained at the
/// top of every `&mut self` operation.
///
/// # Example
///
/// `TexturePool` is crate-private, so this sketch shows the internal call
/// shape rather than compiling:
///
/// ```text
/// let mut pool = TexturePool::with_capacity(device.clone(), 16);
/// let texture = pool.acquire(800, 600, wgpu::TextureFormat::Rgba8UnormSrgb);
///
/// // Use texture.texture() and texture.view() for rendering...
///
/// // Texture automatically returned to pool when dropped
/// ```
// `missing_debug_implementations` is a crate-level `#[expect]`: these types
// hold `wgpu` handles, whose lack of `Debug` is the whole reason it exists.
pub(crate) struct TexturePool {
    inventory: TexturePoolInner,
    return_queue: Arc<Mutex<Vec<GpuTexture>>>,
    device: Arc<wgpu::Device>,
}

impl TexturePool {
    /// Create texture pool with specific max pool size for idle textures
    pub(crate) fn with_capacity(device: Arc<wgpu::Device>, max_pool_size: usize) -> Self {
        Self {
            inventory: TexturePoolInner::new(max_pool_size),
            return_queue: Arc::new(Mutex::new(Vec::with_capacity(max_pool_size))),
            device,
        }
    }

    /// Move every texture waiting in the return queue back into the
    /// inventory. Called at the top of every `&mut self` operation so the
    /// inventory is current before it is read or taken from.
    fn drain_returns(&mut self) {
        let mut returned = self.return_queue.lock();
        for gpu_tex in returned.drain(..) {
            self.inventory.return_texture(gpu_tex);
        }
    }

    /// Acquire a texture from the pool (or create a new one)
    ///
    /// The returned [`PooledTexture`] automatically returns the GPU texture
    /// to the pool when dropped.
    #[must_use]
    pub(crate) fn acquire(
        &mut self,
        width: u32,
        height: u32,
        format: wgpu::TextureFormat,
    ) -> PooledTexture {
        self.drain_returns();
        let desc = TextureDesc {
            width: width.max(1),
            height: height.max(1),
            format,
        };

        // Try to reuse an existing texture
        let gpu_texture = if let Some(existing) = self.inventory.take_matching(&desc) {
            existing
        } else {
            // Create a new GPU texture
            let gpu_tex = self.create_gpu_texture(&desc);
            self.inventory.total_allocated += 1;
            self.inventory.total_memory_bytes += desc.size_bytes();
            tracing::trace!(
                "Created new texture: {:?} (total: {}, memory: {} KB)",
                desc,
                self.inventory.total_allocated,
                self.inventory.total_memory_bytes / 1024
            );
            gpu_tex
        };

        PooledTexture {
            gpu_texture: Some(gpu_texture),
            return_queue: Arc::downgrade(&self.return_queue),
        }
    }

    /// Create a GPU texture matching the given descriptor
    fn create_gpu_texture(&self, desc: &TextureDesc) -> GpuTexture {
        let wgpu_desc = wgpu::TextureDescriptor {
            label: Some("TexturePool Offscreen"),
            size: wgpu::Extent3d {
                width: desc.width,
                height: desc.height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: desc.format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        };

        let texture = self.device.create_texture(&wgpu_desc);
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());

        GpuTexture {
            texture,
            view,
            desc: *desc,
        }
    }

    /// Evict idle offscreen textures according to `level`.
    pub(crate) fn reclaim(&mut self, level: MemoryPressureLevel) {
        self.drain_returns();
        if level == MemoryPressureLevel::Moderate {
            self.inventory
                .trim_to_bytes(self.inventory.max_idle_bytes / 4);
        } else {
            self.inventory.trim_to_bytes(0);
            self.return_queue.lock().shrink_to_fit();
        }
    }

    /// Idle GPU bytes currently retained by the pool.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn idle_bytes(&mut self) -> usize {
        self.drain_returns();
        self.inventory.idle_memory_bytes
    }
}

#[cfg(all(test, feature = "testing"))]
mod tests {
    use super::*;

    fn noop_device() -> Arc<wgpu::Device> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::NOOP,
            backend_options: wgpu::BackendOptions {
                noop: wgpu::NoopBackendOptions::enabled(),
                ..Default::default()
            },
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let adapter =
            pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
                .expect("noop adapter");
        let (device, _queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
                .expect("noop device");
        Arc::new(device)
    }

    #[test]
    fn idle_budget_caps_retained_bytes_and_reclaim_releases_memory() {
        let device = noop_device();
        let mut pool = TexturePool::with_capacity(device, 32);
        // Each 2048x2048 RGBA8 texture is 16 MiB; 5 textures = 80 MiB > 64 MiB idle cap.
        let mut held = Vec::new();
        for _ in 0..5 {
            held.push(pool.acquire(2048, 2048, wgpu::TextureFormat::Rgba8Unorm));
        }
        drop(held);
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
}
