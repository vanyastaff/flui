//! Dynamic rectangle-packed texture atlas (`etagere::AtlasAllocator`) used by
//! [`TextureCache`](super::texture_cache::TextureCache) for icons, 9-patch
//! assets, and sprite sheets up to [`ATLAS_MAX_DIMENSION`] per axis.
//!
//! Unlike an append-only shelf cursor, `etagere::AtlasAllocator` supports O(1)
//! individual slot deallocation and coalescing when an entry is evicted. A page
//! of one level keeps a 1-texel transparent [`GUTTER`] on all four sides of every
//! image; a page of levels gives each image whole cells, filled with its own
//! texels, and each read is clamped inside them ([`PageLevels`]).

use std::num::NonZeroU64;

use etagere::{AllocId, AllocatorOptions, AtlasAllocator, DEFAULT_OPTIONS, size2};
use flui_foundation::IdMint;

mod page_levels;

use super::generation::PageGeneration;
use page_levels::PackedLevels;
pub(crate) use page_levels::{PageLevels, whole_cells};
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

/// Side of the first page of the images drawn with levels: a quarter of the memory of the
/// pages after it, for an application that draws a few.
pub(crate) const ATLAS_FIRST_LEVELS_SIZE: u32 = 1024;

/// Transparent padding, in pixels, reserved on every side (left, right, top,
/// and bottom) of every entry of a page of one level.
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
    levels: PageLevels,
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
        levels: PageLevels,
        generation: PageGeneration,
    ) -> Self {
        let texture = device.create_texture(&TextureDescriptor {
            label: Some("Texture Atlas"),
            size: Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: levels.count(),
            sample_count: 1,
            dimension: TextureDimension::D2,
            format,
            usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let cell = match levels {
            PageLevels::One => 1,
            PageLevels::Five => whole_cells(1) as i32,
        };

        Self {
            texture,
            view,
            width,
            height,
            levels,
            allocator: AtlasAllocator::with_options(
                size2(width as i32, height as i32),
                &AllocatorOptions {
                    alignment: size2(cell, cell),
                    ..DEFAULT_OPTIONS
                },
            ),
            entries: FxHashMap::default(),
            image_ids: IdMint::new(),
            generation,
        }
    }

    /// The placement of this page's texture.
    pub(crate) fn generation(&self) -> PageGeneration {
        self.generation
    }

    /// Allocates space for an image, returning `(image_id, rect)` with `rect` the image's own
    /// texels: inset by [`GUTTER`] on every side on a page of one level, at the start of whole
    /// cells on a page of levels.
    pub(crate) fn allocate(
        &mut self,
        width: u32,
        height: u32,
    ) -> Option<(AtlasImageId, AtlasRect)> {
        let (inset, taken) = match self.levels {
            PageLevels::One => (
                GUTTER,
                [width, height].map(|side| side.saturating_add(2 * GUTTER)),
            ),
            PageLevels::Five => (0, [whole_cells(width), whole_cells(height)]),
        };
        let taken_w = i32::try_from(taken[0]).ok()?;
        let taken_h = i32::try_from(taken[1]).ok()?;
        let alloc = self.allocator.allocate(size2(taken_w, taken_h))?;
        let min_x = u32::try_from(alloc.rectangle.min.x).ok()?;
        let min_y = u32::try_from(alloc.rectangle.min.y).ok()?;
        if min_x.saturating_add(taken[0]) > self.width
            || min_y.saturating_add(taken[1]) > self.height
        {
            self.allocator.deallocate(alloc.id);
            return None;
        }
        let Ok(raw_id) = self.image_ids.next() else {
            self.allocator.deallocate(alloc.id);
            return None;
        };

        let rect = AtlasRect::new(min_x + inset, min_y + inset, width, height);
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

    /// Uploads the `RGBA8` texels of `image_id`: on a page of one level with a zeroed
    /// [`GUTTER`]-texel border on all four sides, on a page of levels every level of whole
    /// cells ([`PackedLevels`]).
    pub(crate) fn upload_image(&self, queue: &Queue, image_id: AtlasImageId, data: &[u8]) {
        let Some(entry) = self.entries.get(&image_id) else {
            return;
        };
        let rect = entry.rect;
        match self.levels {
            PageLevels::One => {
                let pad = GUTTER * 2;
                let size = [rect.width + pad, rect.height + pad];
                let padded = with_gutter(data, rect);
                self.write_level(queue, 0, [rect.x - GUTTER, rect.y - GUTTER], size, &padded);
            }
            PageLevels::Five => {
                let mut level = PackedLevels::new(data, rect.width, rect.height);
                for index in 0..self.levels.count() {
                    if index > 0 {
                        level = level.halved();
                    }
                    let origin = [rect.x >> index, rect.y >> index];
                    self.write_level(queue, index, origin, level.size(), level.texels());
                }
            }
        }
    }

    fn write_level(
        &self,
        queue: &Queue,
        mip_level: u32,
        [x, y]: [u32; 2],
        [width, height]: [u32; 2],
        texels: &[u8],
    ) {
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.texture,
                mip_level,
                origin: wgpu::Origin3d { x, y, z: 0 },
                aspect: wgpu::TextureAspect::All,
            },
            texels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width * 4),
                rows_per_image: Some(height),
            },
            Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
    }

    /// The levels this page holds of each of its images.
    pub(crate) const fn levels(&self) -> PageLevels {
        self.levels
    }

    /// The bytes of the page's texture.
    pub(crate) fn bytes(&self) -> u64 {
        self.levels.page_bytes(self.width, self.height)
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

/// The texels of `rect`'s image with a transparent border of [`GUTTER`] texels.
fn with_gutter(data: &[u8], rect: AtlasRect) -> Vec<u8> {
    let own_row = (rect.width as usize) * 4;
    let row_bytes = ((rect.width + 2 * GUTTER) as usize) * 4;
    let left = (GUTTER as usize) * 4;
    let mut padded = vec![0u8; row_bytes * ((rect.height + 2 * GUTTER) as usize)];
    for (row, own) in padded
        .chunks_exact_mut(row_bytes)
        .skip(GUTTER as usize)
        .zip(data.chunks_exact(own_row))
    {
        row[left..left + own_row].copy_from_slice(own);
    }
    padded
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
        let mut atlas = TextureAtlas::new(
            &device,
            64,
            64,
            TextureFormat::Rgba8Unorm,
            PageLevels::One,
            generation,
        );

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
