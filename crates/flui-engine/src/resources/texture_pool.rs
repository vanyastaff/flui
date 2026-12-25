//! Texture pooling for offscreen rendering.
//!
//! A texture is lent as a [`PooledTexture`], whose drop gives it back: no exit
//! of a frame, an error or an unwind included, loses one.
//!
//! The pool is a holder of the memory ledger (ADR-0461): the textures lent
//! are its pinned bytes, the idle ones its transient bytes, each idle texture
//! aged by the draw that returned it. A texture the pool drops, evicted or
//! pushed out by a full pool, may still be read by work already submitted: its
//! bytes are retired, not released.

use std::sync::Arc;

use flui_foundation::{MemoryHolderKind, sync::CrossThreadMutex};

use crate::resources::memory::{
    DrawTick, DroppedBytes, Evicted, HolderReport, MemoryClass, MemoryHolder,
};

/// The draws an idle pooled texture may sit unused before the memory pass
/// evicts it, matching `UniformPool`'s idle window.
pub(crate) const IDLE_EVICTION_DRAWS: u64 = 120;

/// The most idle textures the frame's pool keeps. A wide blur draws into up
/// to twenty, each of a size of its own, so a frame of several blurred panels
/// holds dozens at once: a pool smaller than that creates the rest anew each
/// frame. The memory ledger bounds the bytes.
pub(crate) const MAX_IDLE: usize = 256;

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
    /// The texture's bytes: every texel of its one sample.
    pub(crate) fn size_bytes(&self) -> u64 {
        let bpp = u64::from(self.format.block_copy_size(None).unwrap_or(4));
        u64::from(self.width) * u64::from(self.height) * bpp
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

/// What a pool shares with the handles it lent.
///
/// Locked to count or to swap a list, on the thread that draws: a painter's
/// textures are taken and dropped there, a few dozen a frame, so nobody waits.
/// It is a lock because the painter that owns the pool moves between threads.
#[derive(Default)]
struct Loans {
    /// The textures of dropped handles, until the pool takes them in.
    returned: Vec<GpuTexture>,
    /// The bytes of the textures whose handles are out.
    lent_bytes: u64,
}

type Home = CrossThreadMutex<Loans>;

/// A texture the pool lent. Dropping it gives the texture back, on a frame's
/// error and unwind as on its success.
///
/// A texture may be lent again once every pass that reads it has its place in
/// the frame, ahead of the passes encoded next: a handle lives at least as
/// long as that. A 3D scene is recorded on another thread and placed later, so
/// the surfaces it samples are held until then (ADR-0432,
/// `Scene3dResources::held_live`).
pub(crate) struct PooledTexture {
    /// Empty only while the handle drops.
    texture: Option<GpuTexture>,
    /// Whether a cache owns the texture ([`Self::keep`]).
    kept: bool,
    home: Arc<Home>,
}

impl Drop for PooledTexture {
    fn drop(&mut self) {
        if !self.kept
            && let Some(texture) = self.texture.take()
        {
            let mut loans = self.home.lock();
            loans.lent_bytes = loans.lent_bytes.saturating_sub(texture.desc.size_bytes());
            loans.returned.push(texture);
        }
    }
}

impl std::fmt::Debug for PooledTexture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PooledTexture")
            .field("desc", &self.lent().desc)
            .finish_non_exhaustive()
    }
}

impl PooledTexture {
    /// Makes the texture its holder's: a cache that reads it in later frames
    /// and counts its bytes. Dropping the handle frees it from then on, until
    /// [`Self::give_back`].
    pub(crate) fn keep(&mut self) {
        if !self.kept {
            self.kept = true;
            let mut loans = self.home.lock();
            loans.lent_bytes = loans.lent_bytes.saturating_sub(self.size_bytes());
        }
    }

    /// Gives a texture back whether or not it was kept.
    pub(crate) fn give_back(mut self) {
        if self.kept {
            self.home.lock().lent_bytes += self.size_bytes();
            self.kept = false;
        }
    }

    fn lent(&self) -> &GpuTexture {
        self.texture
            .as_ref()
            .expect("BUG: only its drop empties a handle, and nothing reads it after")
    }

    /// The bytes of its texels.
    pub(crate) fn size_bytes(&self) -> u64 {
        self.lent().desc.size_bytes()
    }

    /// Get the underlying wgpu texture
    pub(crate) fn texture(&self) -> &wgpu::Texture {
        &self.lent().texture
    }

    /// Get the default texture view
    pub(crate) fn view(&self) -> &wgpu::TextureView {
        &self.lent().view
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

    /// Makes a texture idle, for future reuse.
    fn take_in(&mut self, gpu_tex: GpuTexture) {
        let incoming_bytes = gpu_tex.desc.size_bytes();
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

/// Offscreen texture pool of one painter.
///
/// Textures are created with `RENDER_ATTACHMENT | TEXTURE_BINDING | COPY_SRC | COPY_DST`
/// usage flags, and come back when their [`PooledTexture`] drops.
// `missing_debug_implementations` is a crate-level `#[expect]`: these types
// hold `wgpu` handles, whose lack of `Debug` is the whole reason it exists.
pub(crate) struct TexturePool {
    inventory: TexturePoolInner,
    /// Where the handles leave their textures.
    home: Arc<Home>,
    /// The scratch [`Self::settle`] reads them through, empty between calls.
    returning: Vec<GpuTexture>,
    /// Textures created since [`Self::take_creations`] last read them.
    creations: u64,
    device: Arc<wgpu::Device>,
}

impl TexturePool {
    /// Create texture pool with specific max pool size for idle textures
    pub(crate) fn with_capacity(device: Arc<wgpu::Device>, max_pool_size: usize) -> Self {
        Self {
            inventory: TexturePoolInner::new(max_pool_size),
            home: Arc::default(),
            returning: Vec::new(),
            creations: 0,
            device,
        }
    }

    /// Acquire a single-sample texture from the pool (or create a new one).
    ///
    /// Dropping the handle gives the texture back: hold it until every pass of
    /// the frame that reads it has its place ([`PooledTexture`]).
    #[must_use]
    pub(crate) fn acquire(
        &mut self,
        width: u32,
        height: u32,
        format: wgpu::TextureFormat,
    ) -> PooledTexture {
        let desc = TextureDesc {
            width: width.max(1),
            height: height.max(1),
            format,
        };
        self.settle();
        let gpu_texture = if let Some(existing) = self.inventory.take_matching(&desc) {
            existing
        } else {
            let gpu_tex = self.create_gpu_texture(&desc);
            self.creations = self.creations.saturating_add(1);
            tracing::trace!(
                "Created new texture: {:?} (idle: {} KB)",
                desc,
                self.inventory.idle_memory_bytes / 1024
            );
            gpu_tex
        };
        self.home.lock().lent_bytes += desc.size_bytes();
        PooledTexture {
            texture: Some(gpu_texture),
            kept: false,
            home: Arc::clone(&self.home),
        }
    }

    /// Whether [`Self::acquire`] of this size and format would take an idle
    /// texture rather than create one.
    pub(crate) fn holds_idle(
        &mut self,
        width: u32,
        height: u32,
        format: wgpu::TextureFormat,
    ) -> bool {
        let desc = TextureDesc {
            width: width.max(1),
            height: height.max(1),
            format,
        };
        self.settle();
        self.inventory
            .available
            .iter()
            .any(|idle| idle.texture.desc == desc)
    }

    /// Create a GPU texture matching the given descriptor
    fn create_gpu_texture(&self, desc: &TextureDesc) -> GpuTexture {
        let usage = wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST;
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

    /// The textures created since the last call, which a frame reports as
    /// `GpuWork::texture_creations`.
    pub(crate) fn take_creations(&mut self) -> u64 {
        std::mem::take(&mut self.creations)
    }

    /// Takes in what the handles dropped since the last call gave back.
    fn settle(&mut self) {
        std::mem::swap(&mut self.returning, &mut self.home.lock().returned);
        for texture in self.returning.drain(..) {
            self.inventory.take_in(texture);
        }
    }

    /// Idle GPU bytes currently retained by the pool.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn idle_bytes(&mut self) -> u64 {
        self.settle();
        self.inventory.idle_memory_bytes
    }
}

impl MemoryHolder for TexturePool {
    fn report(&mut self, report: &mut HolderReport<'_>) {
        self.settle();
        let lent_bytes = self.home.lock().lent_bytes;
        let inventory = &mut self.inventory;
        let kind = MemoryHolderKind::LayerTextures;
        report.held(kind, MemoryClass::Transient, inventory.idle_memory_bytes);
        report.held(kind, MemoryClass::Pinned, lent_bytes);
        report.dropped(kind, &mut inventory.dropped);
    }

    fn begin_draw(&mut self, now: DrawTick) {
        // What came back belongs to the draw that ends here.
        self.settle();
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
        self.settle();
        Evicted {
            bytes: self.inventory.evict(before, need),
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
        drop(lent);
        let memory = ledger.measure(&mut [&mut pool]);
        assert_eq!((memory.pinned, memory.transient), (0, 64 * 64 * 4));
    }

    /// Whatever ends the frame that held a texture, the next one draws in it.
    ///
    /// Red-check: with nothing done in the drop of `PooledTexture`, the pool
    /// creates two textures and counts the lost one as lent.
    #[test]
    fn a_frame_that_unwinds_loses_no_texture() {
        const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
        let mut pool = TexturePool::with_capacity(crate::tests::support::noop_device(), 8);
        let frame = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _content = pool.acquire(64, 64, FORMAT);
            panic!("the frame");
        }));
        assert!(frame.is_err());
        let memory = MemoryLedger::default().measure(&mut [&mut pool]);
        assert_eq!((memory.pinned, memory.transient), (0, 64 * 64 * 4));
        let _content = pool.acquire(64, 64, FORMAT);
        assert_eq!(pool.take_creations(), 1);
    }

    /// A kept texture is its holder's to count: the pool counts none of it, a
    /// drop frees it, and `give_back` makes it idle.
    ///
    /// Red-check: let the drop push a kept texture, and the freed one is idle;
    /// leave `give_back` without its count, and the other handle's bytes go.
    #[test]
    fn a_kept_texture_is_freed_by_its_drop_and_idle_once_given_back() {
        const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R8Unorm;
        let mut pool = TexturePool::with_capacity(crate::tests::support::noop_device(), 8);
        let read = |pool: &mut TexturePool| {
            let memory = MemoryLedger::default().measure(&mut [pool]);
            (memory.pinned, memory.transient)
        };
        let _lent = pool.acquire(8, 8, FORMAT);
        let mut freed = pool.acquire(16, 16, FORMAT);
        let mut given = pool.acquire(32, 32, FORMAT);
        freed.keep();
        given.keep();
        assert_eq!(read(&mut pool), (64, 0));
        drop(freed);
        assert_eq!(read(&mut pool), (64, 0), "freed, not idle");
        given.give_back();
        assert_eq!(read(&mut pool), (64, 32 * 32));
    }

    #[test]
    fn idle_textures_evict_after_idle_eviction_draws() {
        let device = crate::tests::support::noop_device();
        let mut pool = TexturePool::with_capacity(device, 8);
        let ledger = &mut MemoryLedger::default();
        let tex = pool.acquire(256, 256, wgpu::TextureFormat::Rgba8Unorm);
        drop(tex);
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
    /// Red-check: drop the `dropped.add` in `evict` or in `take_in`,
    /// and the transient class reads 0 while submission 4 is in flight.
    #[test]
    fn a_dropped_pool_texture_stays_counted_until_its_submission_completes() {
        let device = crate::tests::support::noop_device();
        let bytes = 64 * 64 * 4;
        for (row, drop_it) in [
            (
                "evicted",
                (|pool: &mut TexturePool| {
                    pool.settle();
                    let _ = pool.inventory.evict(DrawTick::default().next(), u64::MAX);
                }) as fn(&mut TexturePool),
            ),
            ("pushed out by a full pool", |pool| {
                let other = pool.acquire(32, 32, wgpu::TextureFormat::Rgba8Unorm);
                drop(other);
            }),
        ] {
            let mut pool = TexturePool::with_capacity(device.clone(), 1);
            let ledger = &mut MemoryLedger::default();
            ledger.sweep(SubmissionSerial::default(), SubmissionSerial::new(4));
            let lent = pool.acquire(64, 64, wgpu::TextureFormat::Rgba8Unorm);
            drop(lent);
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
