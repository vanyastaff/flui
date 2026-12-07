//! Dynamic rectangle-packed texture atlas (`etagere::AtlasAllocator`) used by
//! [`TextureCache`](super::texture_cache::TextureCache) for icons, 9-patch
//! assets, and sprite sheets up to [`ATLAS_MAX_DIMENSION`] per axis.
//!
//! Unlike an append-only shelf cursor, `etagere::AtlasAllocator` supports O(1)
//! individual slot deallocation and coalescing when an entry is evicted, while
//! preserving a 1-texel transparent [`GUTTER`] on the right and bottom of every
//! packed image so bilinear sampling never bleeds across neighbours.

use std::num::NonZeroU64;

use etagere::{AllocId, AtlasAllocator, size2};
use flui_foundation::IdMint;
use rustc_hash::FxHashMap;
use wgpu::{
    Device, Extent3d, Queue, Texture, TextureDescriptor, TextureDimension, TextureFormat,
    TextureUsages,
};

/// Rectangle in atlas space.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(crate) struct AtlasRect {
    /// X coordinate (pixels).
    pub x: u32,
    /// Y coordinate (pixels).
    pub y: u32,
    /// Width (pixels).
    pub width: u32,
    /// Height (pixels).
    pub height: u32,
}

impl AtlasRect {
    #[must_use]
    pub(crate) const fn new(x: u32, y: u32, width: u32, height: u32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    /// Exact texel-boundary normalized UVs `([min_u, min_v], [max_u, max_v])`.
    #[must_use]
    pub(crate) fn uv_coords(&self, atlas_width: u32, atlas_height: u32) -> ([f32; 2], [f32; 2]) {
        let aw = atlas_width as f32;
        let ah = atlas_height as f32;
        (
            [self.x as f32 / aw, self.y as f32 / ah],
            [
                (self.x + self.width) as f32 / aw,
                (self.y + self.height) as f32 / ah,
            ],
        )
    }
}

#[derive(Clone, Debug)]
pub(crate) struct AtlasEntry {
    pub rect: AtlasRect,
    pub alloc_id: AllocId,
}

/// Maximum dimension (width or height) for images eligible for atlas packing.
pub(crate) const ATLAS_MAX_DIMENSION: u32 = 256;

/// Default atlas page size (`2048x2048`).
pub(crate) const ATLAS_DEFAULT_SIZE: u32 = 2048;

/// Transparent padding, in pixels, reserved on the right and bottom of every
/// packed entry.
pub(crate) const GUTTER: u32 = 1;

/// Returns `true` when the given image dimensions fit inside an atlas page.
#[must_use]
pub(crate) fn fits_in_atlas(width: u32, height: u32) -> bool {
    width <= ATLAS_MAX_DIMENSION && height <= ATLAS_MAX_DIMENSION && width > 0 && height > 0
}

/// Typed identity of an entry packed inside a [`TextureAtlas`] page, minted by
/// [`IdMint`] so stale handles never collide after eviction or page reset.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct AtlasImageId(NonZeroU64);

/// One `2048x2048` dynamic atlas page backed by `etagere::AtlasAllocator`.
pub(crate) struct TextureAtlas {
    texture: Texture,
    view: wgpu::TextureView,
    width: u32,
    height: u32,
    allocator: AtlasAllocator,
    entries: FxHashMap<AtlasImageId, AtlasEntry>,
    image_ids: IdMint<NonZeroU64>,
}

impl TextureAtlas {
    pub(crate) fn new(device: &Device, width: u32, height: u32, format: TextureFormat) -> Self {
        let texture = device.create_texture(&TextureDescriptor {
            label: Some("Texture Atlas"),
            size: Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format,
            usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());

        Self {
            texture,
            view,
            width,
            height,
            allocator: AtlasAllocator::new(size2(width as i32, height as i32)),
            entries: FxHashMap::default(),
            image_ids: IdMint::new(),
        }
    }

    /// Allocates space (`width + GUTTER`, `height + GUTTER`) for an image,
    /// returning `(image_id, rect)` on hit.
    pub(crate) fn allocate(
        &mut self,
        width: u32,
        height: u32,
    ) -> Option<(AtlasImageId, AtlasRect)> {
        let footprint_w = i32::try_from(width.saturating_add(GUTTER)).ok()?;
        let footprint_h = i32::try_from(height.saturating_add(GUTTER)).ok()?;
        let alloc = self.allocator.allocate(size2(footprint_w, footprint_h))?;
        let x = u32::try_from(alloc.rectangle.min.x).ok()?;
        let y = u32::try_from(alloc.rectangle.min.y).ok()?;
        if x.saturating_add(width).saturating_add(GUTTER) > self.width
            || y.saturating_add(height).saturating_add(GUTTER) > self.height
        {
            self.allocator.deallocate(alloc.id);
            return None;
        }
        let Ok(raw_id) = self.image_ids.next() else {
            self.allocator.deallocate(alloc.id);
            return None;
        };

        let rect = AtlasRect::new(x, y, width, height);
        let image_id = AtlasImageId(raw_id);
        self.entries.insert(
            image_id,
            AtlasEntry {
                rect,
                alloc_id: alloc.id,
            },
        );
        Some((image_id, rect))
    }

    /// Whether this atlas page currently holds zero live allocations.
    #[must_use]
    pub(crate) fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Frees a single previously allocated `image_id`, returning its rectangle
    /// to `etagere::AtlasAllocator` for immediate reuse without resetting live
    /// entries on this page.
    pub(crate) fn deallocate(&mut self, image_id: AtlasImageId) -> bool {
        let Some(entry) = self.entries.remove(&image_id) else {
            return false;
        };
        self.allocator.deallocate(entry.alloc_id);
        true
    }

    /// Reclaims the entire page, invalidating all outstanding `image_id`s
    /// without resetting [`IdMint`] so retired ids are never reissued.
    pub(crate) fn reset(&mut self) {
        self.entries.clear();
        self.allocator.clear();
    }

    /// Uploads `RGBA8` pixels and zeroes the surrounding `GUTTER` strips.
    pub(crate) fn upload_image(&self, queue: &Queue, image_id: AtlasImageId, data: &[u8]) {
        let Some(entry) = self.entries.get(&image_id) else {
            return;
        };
        let rect = entry.rect;

        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.texture,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: rect.x,
                    y: rect.y,
                    z: 0,
                },
                aspect: wgpu::TextureAspect::All,
            },
            data,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(rect.width * 4),
                rows_per_image: Some(rect.height),
            },
            Extent3d {
                width: rect.width,
                height: rect.height,
                depth_or_array_layers: 1,
            },
        );

        static ZERO_STRIP: [u8; 4096 * 4] = [0u8; 4096 * 4];
        let right_bytes = (GUTTER * rect.height) as usize * 4;
        let right_fallback;
        let zeros_right: &[u8] = if right_bytes <= ZERO_STRIP.len() {
            &ZERO_STRIP[..right_bytes]
        } else {
            right_fallback = vec![0u8; right_bytes];
            &right_fallback
        };
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.texture,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: rect.x + rect.width,
                    y: rect.y,
                    z: 0,
                },
                aspect: wgpu::TextureAspect::All,
            },
            zeros_right,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(GUTTER * 4),
                rows_per_image: Some(rect.height),
            },
            Extent3d {
                width: GUTTER,
                height: rect.height,
                depth_or_array_layers: 1,
            },
        );

        let bottom_w = rect.width + GUTTER;
        let bottom_bytes = (bottom_w * GUTTER) as usize * 4;
        let bottom_fallback;
        let zeros_bottom: &[u8] = if bottom_bytes <= ZERO_STRIP.len() {
            &ZERO_STRIP[..bottom_bytes]
        } else {
            bottom_fallback = vec![0u8; bottom_bytes];
            &bottom_fallback
        };
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.texture,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: rect.x,
                    y: rect.y + rect.height,
                    z: 0,
                },
                aspect: wgpu::TextureAspect::All,
            },
            zeros_bottom,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(bottom_w * 4),
                rows_per_image: Some(GUTTER),
            },
            Extent3d {
                width: bottom_w,
                height: GUTTER,
                depth_or_array_layers: 1,
            },
        );
    }

    #[must_use]
    pub(crate) fn shared_view(&self) -> wgpu::TextureView {
        self.view.clone()
    }

    #[must_use]
    pub(crate) const fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    #[must_use]
    pub(crate) fn occupancy_permille(&self) -> u16 {
        let total_pixels = u64::from(self.width) * u64::from(self.height);
        if total_pixels == 0 {
            return 0;
        }
        let used = u64::try_from(self.allocator.allocated_space().max(0)).unwrap_or(0);
        u16::try_from((used.saturating_mul(1000) / total_pixels).min(1000)).unwrap_or(1000)
    }
}
