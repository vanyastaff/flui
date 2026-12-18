//! Dynamic rectangle-packed texture atlas (`etagere::AtlasAllocator`) used by
//! [`TextureCache`](super::texture_cache::TextureCache) for icons, 9-patch
//! assets, and sprite sheets up to [`ATLAS_MAX_DIMENSION`] per axis.
//!
//! Unlike an append-only shelf cursor, `etagere::AtlasAllocator` supports O(1)
//! individual slot deallocation and coalescing when an entry is evicted, while
//! preserving a 1-texel transparent [`GUTTER`] on all four sides of every
//! packed image so bilinear sampling never bleeds across neighbours or stale
//! evicted pixels.

use std::num::NonZeroU64;

use etagere::{AllocId, AtlasAllocator, size2};
use flui_foundation::IdMint;

use super::generation::PageGeneration;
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

/// Transparent padding, in pixels, reserved on every side (left, right, top,
/// and bottom) of every packed entry.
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
    /// The placement of this page's texture: a page made after another went
    /// is another texture, whose bindings are not the old page's.
    generation: PageGeneration,
}

impl TextureAtlas {
    pub(crate) fn new(
        device: &Device,
        width: u32,
        height: u32,
        format: TextureFormat,
        generation: PageGeneration,
    ) -> Self {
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
            texture_binding_view_dimension: None,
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
            generation,
        }
    }

    /// The placement of this page's texture.
    pub(crate) fn generation(&self) -> PageGeneration {
        self.generation
    }

    /// Allocates space (`width + 2 * GUTTER`, `height + 2 * GUTTER`) for an
    /// image, returning `(image_id, rect)` with `rect` inset by [`GUTTER`] on
    /// every side.
    pub(crate) fn allocate(
        &mut self,
        width: u32,
        height: u32,
    ) -> Option<(AtlasImageId, AtlasRect)> {
        let pad = GUTTER.saturating_mul(2);
        let footprint_w = i32::try_from(width.saturating_add(pad)).ok()?;
        let footprint_h = i32::try_from(height.saturating_add(pad)).ok()?;
        let alloc = self.allocator.allocate(size2(footprint_w, footprint_h))?;
        let min_x = u32::try_from(alloc.rectangle.min.x).ok()?;
        let min_y = u32::try_from(alloc.rectangle.min.y).ok()?;
        if min_x.saturating_add(width).saturating_add(pad) > self.width
            || min_y.saturating_add(height).saturating_add(pad) > self.height
        {
            self.allocator.deallocate(alloc.id);
            return None;
        }
        let Ok(raw_id) = self.image_ids.next() else {
            self.allocator.deallocate(alloc.id);
            return None;
        };

        let rect = AtlasRect::new(min_x + GUTTER, min_y + GUTTER, width, height);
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

    /// Uploads `RGBA8` pixels with a zeroed [`GUTTER`]-texel transparent border
    /// on all four sides in one `queue.write_texture` call.
    pub(crate) fn upload_image(&self, queue: &Queue, image_id: AtlasImageId, data: &[u8]) {
        let Some(entry) = self.entries.get(&image_id) else {
            return;
        };
        let rect = entry.rect;
        let pad = GUTTER * 2;
        let padded_w = rect.width + pad;
        let padded_h = rect.height + pad;
        let src_row_bytes = (rect.width as usize) * 4;
        let dst_row_bytes = (padded_w as usize) * 4;
        let x_off = (GUTTER as usize) * 4;

        let mut padded = vec![0u8; dst_row_bytes * (padded_h as usize)];
        for row in 0..(rect.height as usize) {
            let src_start = row * src_row_bytes;
            let dst_start = (row + GUTTER as usize) * dst_row_bytes + x_off;
            if let Some(src_slice) = data.get(src_start..src_start + src_row_bytes) {
                padded[dst_start..dst_start + src_row_bytes].copy_from_slice(src_slice);
            }
        }

        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.texture,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: rect.x - GUTTER,
                    y: rect.y - GUTTER,
                    z: 0,
                },
                aspect: wgpu::TextureAspect::All,
            },
            &padded,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(padded_w * 4),
                rows_per_image: Some(padded_h),
            },
            Extent3d {
                width: padded_w,
                height: padded_h,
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

#[cfg(all(test, feature = "testing"))]
mod tests {
    use super::*;

    #[test]
    fn every_allocation_keeps_a_four_sided_gutter_inset() {
        let (device, _queue) = crate::tests::support::test_device_and_queue("Atlas Gutter Layout");
        let generation = crate::resources::generation::GenerationMint::default()
            .next_page()
            .expect("a fresh mint");
        let mut atlas = TextureAtlas::new(&device, 64, 64, TextureFormat::Rgba8Unorm, generation);

        let (_id_a, a) = atlas.allocate(16, 16).expect("first allocation fits");
        let (_id_b, b) = atlas.allocate(16, 16).expect("second allocation fits");

        assert!(
            a.x >= GUTTER && a.y >= GUTTER,
            "first tile inset on left/top: {a:?}"
        );
        assert!(
            b.x >= GUTTER && b.y >= GUTTER,
            "second tile inset on left/top: {b:?}"
        );

        let horiz_gap =
            b.x.saturating_sub(a.x + a.width)
                .max(a.x.saturating_sub(b.x + b.width));
        let vert_gap =
            b.y.saturating_sub(a.y + a.height)
                .max(a.y.saturating_sub(b.y + b.height));
        assert!(
            horiz_gap >= 2 * GUTTER || vert_gap >= 2 * GUTTER,
            "adjacent tiles must each own their own gutter: a={a:?}, b={b:?}"
        );
    }
}

// The atlas moves to the raster thread and is used there alone (ADR-0091 §4).
static_assertions::assert_impl_all!(TextureAtlas: Send);
static_assertions::assert_not_impl_any!(TextureAtlas: Sync);
