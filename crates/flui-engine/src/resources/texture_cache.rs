//! The GPU textures of decoded images, keyed by the identity of the image's
//! pixel allocation ([`TextureKey`]), so an image drawn again is not uploaded
//! again.
//!
//! An entry holds its source image, which pins the allocation its key names.
//! Images small enough for the shared atlas share one texture; larger ones get
//! a texture of their own. Entries are bounded by a byte budget, counted at
//! pixel size (100 MiB) and enforced at the frame boundary by
//! [`TextureCache::end_frame_maintenance`], which evicts only entries the
//! frame did not draw; [`TextureCache::reclaim`] gives textures back under
//! memory pressure.

use rustc_hash::FxHashMap;
use std::sync::Arc;

use flui_foundation::memory::MemoryPressureLevel;

use wgpu::{
    Device, Extent3d, Origin3d, Queue, TexelCopyBufferLayout, TexelCopyTextureInfo,
    TextureDescriptor, TextureDimension, TextureFormat, TextureUsages, TextureView,
};

/// GPU texture format used for all decoded image data (atlas, standalone, placeholder).
///
/// # Why `Rgba8Unorm` and NOT `Rgba8UnormSrgb`
///
/// The onscreen surface format is `Bgra8Unorm` / `Rgba8Unorm` (UNorm, plain
/// gamma-space storage, per Impeller parity — see `surface::color::select_sdr`).
/// When sampling an `*Srgb` texture, the GPU
/// hardware applies the sRGB→linear EOTF on every texel read, converting the
/// stored byte/255 value to a linear float. The shader then writes that linear
/// float into the UNorm surface, which stores it as-is — so a mid-tone byte
/// 0x80 in the PNG becomes ≈0x37 on screen (much too dark).
///
/// Using `Rgba8Unorm` for image textures means the GPU samples byte/255
/// verbatim (no EOTF), the shader outputs that value unchanged, and the UNorm
/// surface stores it as byte/255 — so 0x80 in → 0x80 out. This matches
/// Impeller's behavior: `solid_fill.frag` and the image blit shader both
/// operate in gamma space with UNorm textures and a UNorm surface.
pub(crate) const IMAGE_TEXTURE_FORMAT: TextureFormat = TextureFormat::Rgba8Unorm;

/// Cache key for a texture: what a caller asks for, not an external texture
/// identity (that is `flui_painting::paint::TextureId`).
#[derive(Debug, Clone)]
pub(crate) struct TextureKey(flui_painting::paint::Image);

impl PartialEq for TextureKey {
    fn eq(&self, other: &Self) -> bool {
        self.0.data_ptr() == other.0.data_ptr()
    }
}

impl Eq for TextureKey {}

impl std::hash::Hash for TextureKey {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.0.data_ptr().hash(state);
    }
}

impl TextureKey {
    /// Create an owned allocation-identity key (O(1), without copying pixels).
    ///
    /// Use with [`flui_painting::paint::Image::data_ptr()`] so that images
    /// sharing the same underlying allocation are deduplicated without
    /// hashing the full pixel buffer.
    pub(crate) fn from_image(image: &flui_painting::paint::Image) -> Self {
        // The cache and recorded commands must pin this allocation until their
        // keys retire; otherwise an allocator can reuse its address for new pixels.
        Self(image.clone_handle())
    }
}

/// Cached texture entry
#[derive(Debug)]
pub(crate) struct CachedTexture {
    /// Texture view for rendering. The underlying `wgpu::Texture` is kept
    /// alive by the view itself (`wgpu::TextureView` holds a clone of it),
    /// so a separate `texture` field would be a second strong reference no
    /// reader ever takes.
    pub view: TextureView,
    /// Number of times this texture has been used
    pub use_count: usize,
    /// Whether the last finished frame drew this texture: what a moderate
    /// memory-pressure trim keeps between frames, when every `use_count` has
    /// been reset.
    pub drawn_last_frame: bool,
    /// Size in bytes (for memory tracking)
    pub size_bytes: usize,
    /// UV rectangle for atlas entries.
    ///
    /// `None` means this texture occupies its own standalone GPU texture
    /// (UVs are implicitly `[0, 0, 1, 1]`).
    ///
    /// `Some([u_min, v_min, u_max, v_max])` means this entry lives inside
    /// the shared `TextureAtlas` (`crate::resources::atlas::TextureAtlas`) and should use these UVs
    /// when constructing a `TextureInstance` (`crate::record::instancing::TextureInstance`).
    pub uv_rect: Option<[f32; 4]>,
}

impl CachedTexture {
    /// Create new cached texture entry (standalone, not in atlas)
    fn new(view: TextureView, width: u32, height: u32) -> Self {
        // Widen to usize BEFORE multiplying: `width * height * 4` in u32 panics
        // (debug overflow-checks) for large dimensions whose product exceeds
        // u32::MAX. RGBA8 = 4 bytes per pixel.
        let size_bytes = width as usize * height as usize * 4;
        Self {
            view,
            use_count: 0,
            drawn_last_frame: false,
            size_bytes,
            uv_rect: None,
        }
    }

    /// Create a cached texture entry backed by the shared atlas.
    fn new_atlas(atlas_view: TextureView, width: u32, height: u32, uv_rect: [f32; 4]) -> Self {
        // Size accounting: the pixels live inside the atlas, but we still
        // track per-entry byte usage for memory budgeting. Widen to usize before
        // multiplying so large dimensions cannot overflow u32.
        let size_bytes = width as usize * height as usize * 4;
        Self {
            view: atlas_view,
            use_count: 0,
            drawn_last_frame: false,
            size_bytes,
            uv_rect: Some(uv_rect),
        }
    }

    /// Returns `true` when this entry is stored inside the shared atlas.
    #[must_use]
    pub(crate) fn is_atlas_entry(&self) -> bool {
        self.uv_rect.is_some()
    }

    /// Increment use counter
    fn record_use(&mut self) {
        self.use_count += 1;
    }
}

/// Outcome of one frame-boundary [`TextureCache::end_frame_maintenance`] pass.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct FrameMaintenance {
    /// Number of standalone textures evicted to stay within the memory budget.
    pub evicted: usize,
    /// `true` when the shared atlas was reclaimed this frame.
    pub atlas_reset: bool,
}

/// GPU Texture Cache
///
/// Manages texture loading, caching, and reuse for optimal performance.
///
/// Small images (both dimensions <= `ATLAS_MAX_DIMENSION` private constant)
/// are automatically packed into a shared `TextureAtlas`,
/// reducing draw calls for icon-heavy UIs. Larger images get standalone
/// GPU textures as before.
///
/// The record path reaches it through `load_from_rgba` (bytes the caller
/// already decoded) and `get`; frame-boundary reclamation runs through
/// `end_frame_maintenance`.
// `missing_debug_implementations` is a crate-level `#[expect]`: these types
// hold `wgpu` handles, whose lack of `Debug` is the whole reason it exists.
pub(crate) struct TextureCache {
    /// Cached textures by ID
    textures: FxHashMap<TextureKey, CachedTexture>,
    /// Statistics
    cache_hits: usize,
    cache_misses: usize,
    /// Device reference (for creating textures) - Arc for safe shared ownership
    device: Arc<Device>,
    /// Queue reference (for uploading data) - Arc for safe shared ownership
    queue: Arc<Queue>,
    /// Maximum memory budget in bytes (default 100 MB)
    max_memory_bytes: usize,
    /// Shared texture atlas for small images (icons, thumbnails).
    ///
    /// Images with both dimensions <= `ATLAS_MAX_DIMENSION` are packed here.
    /// When the atlas is full, allocation falls back to standalone textures.
    /// Created on the first atlas-eligible upload, and released under critical
    /// memory pressure until the next one.
    atlas: Option<crate::resources::atlas::TextureAtlas>,
    /// Set when an atlas allocation fails (the shelf packer is full). Read at
    /// the frame boundary by [`Self::end_frame_maintenance`] to decide whether
    /// to reclaim the atlas; cleared once the atlas is reset.
    atlas_full: bool,
    /// Incremented whenever textures or the shared atlas are evicted or reset,
    /// allowing `GpuReplay` to cache `wgpu::BindGroup`s across steady frames.
    bind_group_epoch: u64,
}

impl TextureCache {
    /// Create a new texture cache
    pub(crate) fn new(device: Arc<Device>, queue: Arc<Queue>) -> Self {
        Self {
            textures: FxHashMap::default(),
            cache_hits: 0,
            cache_misses: 0,
            device,
            queue,
            max_memory_bytes: 100 * 1024 * 1024, // 100 MB default
            atlas: None,
            atlas_full: false,
            bind_group_epoch: 0,
        }
    }

    #[inline]
    pub(crate) fn bind_group_epoch(&self) -> u64 {
        self.bind_group_epoch
    }

    /// The shared atlas in `slot`, created on first use. Takes the fields, not
    /// `self`, so it can run while an entry of `textures` is borrowed.
    fn atlas_in<'a>(
        slot: &'a mut Option<crate::resources::atlas::TextureAtlas>,
        device: &Device,
    ) -> &'a mut crate::resources::atlas::TextureAtlas {
        slot.get_or_insert_with(|| {
            tracing::debug!(
                size = crate::resources::atlas::ATLAS_DEFAULT_SIZE,
                threshold = crate::resources::atlas::ATLAS_MAX_DIMENSION,
                "Texture atlas initialized"
            );
            crate::resources::atlas::TextureAtlas::new(
                device,
                crate::resources::atlas::ATLAS_DEFAULT_SIZE,
                crate::resources::atlas::ATLAS_DEFAULT_SIZE,
                IMAGE_TEXTURE_FORMAT,
            )
        })
    }

    /// Whether the atlas's GPU texture is allocated.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn has_atlas_texture(&self) -> bool {
        self.atlas.is_some()
    }

    /// Load texture from RGBA bytes
    ///
    /// # Arguments
    /// * `id` - Texture identifier
    /// * `width` - Texture width
    /// * `height` - Texture height
    /// * `data` - RGBA8 pixel data (width × height × 4 bytes)
    pub(crate) fn load_from_rgba(
        &mut self,
        id: TextureKey,
        width: u32,
        height: u32,
        data: &[u8],
    ) -> Result<&CachedTexture, String> {
        use std::collections::hash_map::Entry;

        // Validate data size. Widen to usize BEFORE multiplying so an oversized
        // (width, height) returns a clean Err here instead of panicking in the
        // u32 multiply under debug overflow-checks.
        let expected_size = width as usize * height as usize * 4;
        if data.len() != expected_size {
            return Err(format!(
                "Invalid RGBA data size: expected {}, got {}",
                expected_size,
                data.len()
            ));
        }

        // Use entry API to avoid double lookup
        match self.textures.entry(id) {
            Entry::Occupied(mut entry) => {
                // Cache hit
                self.cache_hits += 1;
                entry.get_mut().record_use();
                Ok(entry.into_mut())
            }
            Entry::Vacant(entry) => {
                // Cache miss - create texture
                self.cache_misses += 1;

                let queue = &self.queue;

                // Try atlas for small images (icons, thumbnails)
                if crate::resources::atlas::fits_in_atlas(width, height) {
                    let atlas = Self::atlas_in(&mut self.atlas, &self.device);
                    if let Some((image_id, rect)) = atlas.allocate(width, height) {
                        // Upload to atlas sub-region
                        atlas.upload_image(queue, image_id, data);

                        let (atlas_w, atlas_h) = atlas.dimensions();
                        let (min_uv, max_uv) = rect.uv_coords(atlas_w, atlas_h);
                        let uv_rect = [min_uv[0], min_uv[1], max_uv[0], max_uv[1]];

                        // Re-use the atlas GPU texture and view for the cache entry
                        // NOTE: wgpu::Texture is not Clone, so we create a fresh
                        // view each time.  All atlas entries share the same
                        // underlying GPU allocation — the view is lightweight.
                        let atlas_view = atlas.shared_view();

                        let cached_texture =
                            CachedTexture::new_atlas(atlas_view, width, height, uv_rect);

                        tracing::trace!(
                            width,
                            height,
                            image_id,
                            ?uv_rect,
                            "Image packed into atlas"
                        );

                        return Ok(entry.insert(cached_texture));
                    }
                    // Atlas full — fall through to standalone texture, and flag
                    // the atlas for frame-boundary reclamation (see
                    // `end_frame_maintenance`).
                    let utilization = atlas.utilization();
                    self.atlas_full = true;
                    tracing::debug!(
                        width,
                        height,
                        atlas_utilization = %format!("{:.1}%", utilization * 100.0),
                        "Atlas full, falling back to standalone texture"
                    );
                }

                // Standalone texture (large image or atlas full)
                let device = &self.device;

                let texture = device.create_texture(&TextureDescriptor {
                    label: Some("Cached Texture"),
                    size: Extent3d {
                        width,
                        height,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: TextureDimension::D2,
                    format: IMAGE_TEXTURE_FORMAT,
                    usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
                    view_formats: &[],
                });

                // Upload data
                queue.write_texture(
                    TexelCopyTextureInfo {
                        texture: &texture,
                        mip_level: 0,
                        origin: Origin3d::ZERO,
                        aspect: wgpu::TextureAspect::All,
                    },
                    data,
                    TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(4 * width),
                        rows_per_image: Some(height),
                    },
                    Extent3d {
                        width,
                        height,
                        depth_or_array_layers: 1,
                    },
                );

                let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
                let cached_texture = CachedTexture::new(view, width, height);

                Ok(entry.insert(cached_texture))
            }
        }
    }

    /// Get cached texture (without loading)
    pub(crate) fn get(&mut self, id: &TextureKey) -> Option<&CachedTexture> {
        if let Some(cached) = self.textures.get_mut(id) {
            cached.record_use();
            self.cache_hits += 1;
            Some(cached)
        } else {
            None
        }
    }

    /// Total memory used by all cached textures in bytes
    pub(crate) fn memory_bytes(&self) -> usize {
        self.textures.values().map(|t| t.size_bytes).sum()
    }

    /// Evict textures when total memory exceeds the budget
    ///
    /// Removes textures with `use_count == 0` until memory is within budget.
    /// Returns the number of evicted textures.
    pub(crate) fn evict_over_budget(&mut self) -> usize {
        let current = self.memory_bytes();
        if current <= self.max_memory_bytes {
            return 0;
        }

        // Collect unused texture keys sorted by size (largest first for fastest reclaim)
        let mut unused: Vec<(TextureKey, usize)> = self
            .textures
            .iter()
            .filter(|(_, t)| t.use_count == 0)
            .map(|(id, t)| (id.clone(), t.size_bytes))
            .collect();
        unused.sort_by_key(|entry| std::cmp::Reverse(entry.1));

        let mut freed = 0usize;
        let mut evicted = 0usize;
        let overshoot = current - self.max_memory_bytes;

        for (id, size) in unused {
            self.textures.remove(&id);
            freed += size;
            evicted += 1;
            if freed >= overshoot {
                break;
            }
        }

        if evicted > 0 {
            self.bind_group_epoch = self.bind_group_epoch.wrapping_add(1);
        }
        evicted
    }

    /// Reset use counters.
    ///
    /// Sets all `use_count` to 0 so the next frame can detect unused textures.
    /// Run at the END of frame maintenance, after eviction has read this
    /// frame's counts — see [`Self::end_frame_maintenance`].
    pub(crate) fn reset_use_counters(&mut self) {
        for texture in self.textures.values_mut() {
            texture.drawn_last_frame = texture.use_count > 0;
            texture.use_count = 0;
        }
    }

    /// Give back GPU textures the next frames can upload again, for `level`.
    ///
    /// [`Moderate`](MemoryPressureLevel::Moderate) evicts the standalone
    /// textures the last frame did not draw; the atlas, whose slots are not
    /// freed one by one, stays. [`Critical`](MemoryPressureLevel::Critical)
    /// evicts every texture and releases the atlas texture. Each key holds its source
    /// image, so eviction also releases the decoded pixels the cache pinned;
    /// a texture still on screen is uploaded again from the scene's own image
    /// on the next frame. Call between frames, after the last submit:
    /// submitted GPU work keeps the textures it reads alive.
    pub(crate) fn reclaim(&mut self, level: MemoryPressureLevel) {
        self.bind_group_epoch = self.bind_group_epoch.wrapping_add(1);
        if level == MemoryPressureLevel::Moderate {
            self.textures
                .retain(|_, texture| texture.is_atlas_entry() || texture.drawn_last_frame);
        } else {
            self.textures.clear();
            // Its GPU texture goes too; the next atlas-eligible upload
            // allocates a fresh one.
            self.atlas = None;
            self.atlas_full = false;
        }
    }

    /// Marks the atlas full, as a failed allocation does.
    #[cfg(test)]
    pub(crate) fn mark_atlas_full(&mut self) {
        self.atlas_full = true;
    }

    /// Reclaim the shared atlas if it filled up and holds stale entries.
    ///
    /// The shelf packer never frees individual slots, so once it fills, every
    /// subsequent small image falls back to a standalone texture and loses
    /// atlas batching for the rest of the session. When that has happened AND
    /// at least one atlas-backed entry went unused this frame (a stale slot to
    /// reclaim), drop ALL atlas entries and reset the packer; the still-live
    /// ones re-pack from their source image on the next frame (a one-frame
    /// standalone blip, then back in the atlas).
    ///
    /// Skips the reset when every atlas entry was used this frame — the working
    /// set genuinely exceeds the atlas, so a reset would immediately refill and
    /// thrash. Returns `true` when the atlas was reset.
    ///
    /// Must run before [`Self::reset_use_counters`] so per-entry `use_count`
    /// still reflects this frame.
    fn maybe_reset_atlas(&mut self) -> bool {
        if !self.atlas_full {
            return false;
        }
        let has_stale = self
            .textures
            .values()
            .any(|t| t.is_atlas_entry() && t.use_count == 0);
        if !has_stale {
            // Working set fills the atlas; resetting now would only thrash.
            return false;
        }
        self.textures.retain(|_, t| !t.is_atlas_entry());
        if let Some(atlas) = &mut self.atlas {
            atlas.reset();
        }
        self.atlas_full = false;
        self.bind_group_epoch = self.bind_group_epoch.wrapping_add(1);
        true
    }

    /// Frame-boundary cache maintenance — call once per frame AFTER rendering.
    ///
    /// Order is load-bearing: stale-atlas detection and budget eviction read
    /// this frame's `use_count`s, THEN the counters reset for the next frame.
    /// Resetting first would leave every entry at `use_count == 0` and evict
    /// the whole cache each frame, defeating cross-frame reuse; the sequence
    /// lives here so callers cannot reorder it.
    pub(crate) fn end_frame_maintenance(&mut self) -> FrameMaintenance {
        let atlas_reset = self.maybe_reset_atlas();
        let evicted = self.evict_over_budget();
        self.reset_use_counters();
        FrameMaintenance {
            evicted,
            atlas_reset,
        }
    }

    /// Occupancy of the shared image atlas in permille (`0..=1000`).
    #[must_use]
    pub(crate) fn atlas_occupancy_permille(&self) -> u16 {
        self.atlas
            .as_ref()
            .map_or(0, super::atlas::TextureAtlas::occupancy_permille)
    }

    // ===== Asset Integration =====

    // ===== Atlas Access =====
}
