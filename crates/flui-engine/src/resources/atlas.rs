//! The shelf-packed texture atlas the image cache puts small images in: images
//! of at most [`ATLAS_MAX_DIMENSION`] on each side share one
//! [`ATLAS_DEFAULT_SIZE`]-square texture, each followed by a transparent
//! [`GUTTER`] so bilinear sampling never reads a neighbour. When the atlas is
//! full the image falls back to a texture of its own.

use rustc_hash::FxHashMap;

use wgpu::{
    Device, Extent3d, Queue, Texture, TextureDescriptor, TextureDimension, TextureFormat,
    TextureUsages,
};

/// Rectangle in atlas space
#[derive(Copy, Clone, Debug, PartialEq)]
pub(crate) struct AtlasRect {
    /// X coordinate (pixels)
    pub x: u32,
    /// Y coordinate (pixels)
    pub y: u32,
    /// Width (pixels)
    pub width: u32,
    /// Height (pixels)
    pub height: u32,
}

impl AtlasRect {
    /// Create a new atlas rectangle
    #[must_use]
    pub(crate) const fn new(x: u32, y: u32, width: u32, height: u32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    /// Get UV coordinates (0.0 - 1.0) for this rect in the atlas.
    ///
    /// Returns exact texel-boundary UVs: `min_u = x / atlas_width`, etc.
    /// Bilinear bleed into neighboring entries is prevented not by shrinking
    /// the UV range but by [`TextureAtlas::upload_image`] zeroing the 1px
    /// [`GUTTER`] strips on the right and bottom of every uploaded image. A
    /// transparent gutter absorbs the bilinear footprint without distorting the
    /// sampling grid — so a 2-pixel image drawn 1:1 still samples its own
    /// texel centers crisply.
    ///
    /// # Arguments
    ///
    /// * `atlas_width` - Total atlas width
    /// * `atlas_height` - Total atlas height
    ///
    /// # Returns
    ///
    /// `([min_u, min_v], [max_u, max_v])` in normalized atlas space.
    #[must_use]
    pub(crate) fn uv_coords(&self, atlas_width: u32, atlas_height: u32) -> ([f32; 2], [f32; 2]) {
        let aw = atlas_width as f32;
        let ah = atlas_height as f32;
        let min_u = self.x as f32 / aw;
        let min_v = self.y as f32 / ah;
        let max_u = (self.x + self.width) as f32 / aw;
        let max_v = (self.y + self.height) as f32 / ah;

        ([min_u, min_v], [max_u, max_v])
    }
}

/// Texture atlas entry
///
/// The `image_id: u32` field was dropped from this struct. It was
/// set on construction but read by zero consumers in the workspace
/// -- the `FxHashMap<u32, AtlasEntry>` keying inside `TextureAtlas`
/// is the canonical ID source, and the field was duplicate
/// bookkeeping.
#[derive(Clone, Debug)]
pub(crate) struct AtlasEntry {
    /// Rectangle in atlas
    pub rect: AtlasRect,
}

/// Maximum dimension (width or height) for images eligible for atlas packing.
///
/// Images with both width and height at or below this threshold are routed to
/// the atlas instead of getting a standalone GPU texture. Typical icons and
/// thumbnails are well below 256x256.
pub(crate) const ATLAS_MAX_DIMENSION: u32 = 256;

/// Default atlas texture size (2048x2048).
pub(crate) const ATLAS_DEFAULT_SIZE: u32 = 2048;

/// Transparent padding, in pixels, reserved on the right and bottom of every
/// packed entry.
///
/// Bilinear filtering at a fractional device scale reaches up to half a texel
/// past the sampled coordinate; with edge-to-edge packing that footprint spills
/// into the neighboring image and produces a wrong-color fringe. A 1px gutter
/// cleared to transparent zeros by [`TextureAtlas::upload_image`] absorbs the
/// bilinear footprint without distorting the sampling grid. Unlike a half-texel
/// UV inset — which compresses the per-pixel sampling grid and blurs small
/// images — transparent gutter strips leave [`AtlasRect::uv_coords`] at exact
/// texel boundaries so a 1:1 draw samples each texel crisply. Impeller's glyph
/// atlas uses a 2px gutter for mip safety; this atlas is mip-free
/// (`mip_level_count: 1`), so a single texel is sufficient.
pub(crate) const GUTTER: u32 = 1;

/// Returns `true` when the given image dimensions fit inside the atlas.
#[must_use]
pub(crate) fn fits_in_atlas(width: u32, height: u32) -> bool {
    width <= ATLAS_MAX_DIMENSION && height <= ATLAS_MAX_DIMENSION && width > 0 && height > 0
}

/// Simple texture atlas using shelf packing
///
/// Packs images into horizontal shelves to minimize wasted space.
/// Good for images of varying sizes.
pub(crate) struct TextureAtlas {
    /// GPU texture
    texture: Texture,

    /// Shared default view covering the entire atlas texture
    view: wgpu::TextureView,

    /// Atlas width
    width: u32,

    /// Atlas height
    height: u32,

    /// Current shelf Y position
    current_shelf_y: u32,

    /// Current shelf height
    current_shelf_height: u32,

    /// Current X position in shelf
    current_x: u32,

    /// Allocated entries
    entries: FxHashMap<u32, AtlasEntry>,

    /// Next available image ID
    next_image_id: u32,
}

impl TextureAtlas {
    /// Create a new texture atlas
    ///
    /// # Arguments
    ///
    /// * `device` - GPU device
    /// * `width` - Atlas width in pixels
    /// * `height` - Atlas height in pixels
    /// * `format` - Texture format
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
            current_shelf_y: 0,
            current_shelf_height: 0,
            current_x: 0,
            entries: FxHashMap::default(),
            next_image_id: 1,
        }
    }

    /// Allocate space for an image in the atlas.
    ///
    /// Each entry reserves a [`GUTTER`]-pixel transparent margin on its right
    /// and bottom so bilinear filtering of one image never bleeds into the next.
    /// The cursor therefore advances by `width + GUTTER` / `height + GUTTER`, and
    /// every fits check reserves the gutter as well.
    ///
    /// # Arguments
    ///
    /// * `width` - Image width
    /// * `height` - Image height
    ///
    /// # Returns
    ///
    /// Image ID and atlas rectangle, or None if atlas is full
    pub(crate) fn allocate(&mut self, width: u32, height: u32) -> Option<(u32, AtlasRect)> {
        // Footprint including the right/bottom gutter. `saturating_add` keeps the
        // comparison sound even for pathological dimensions near u32::MAX (the
        // routing gate `fits_in_atlas` already bounds real inputs to 256).
        let footprint_w = width.saturating_add(GUTTER);
        let footprint_h = height.saturating_add(GUTTER);

        // Check if image (plus gutter) fits in the current shelf.
        if self.current_x + footprint_w <= self.width
            && self.current_shelf_y + footprint_h <= self.height
        {
            // Grow the shelf to include this entry's gutter.
            if footprint_h > self.current_shelf_height {
                self.current_shelf_height = footprint_h;
            }

            let rect = AtlasRect::new(self.current_x, self.current_shelf_y, width, height);
            self.current_x += footprint_w;

            let image_id = self.next_image_id;
            self.next_image_id += 1;

            self.entries.insert(image_id, AtlasEntry { rect });

            Some((image_id, rect))
        } else {
            // Try next shelf. `current_shelf_height` already includes the gutter
            // of the tallest entry on the previous shelf.
            self.current_shelf_y += self.current_shelf_height;
            self.current_shelf_height = footprint_h;
            self.current_x = 0;

            if self.current_shelf_y + footprint_h <= self.height && footprint_w <= self.width {
                let rect = AtlasRect::new(self.current_x, self.current_shelf_y, width, height);
                self.current_x += footprint_w;

                let image_id = self.next_image_id;
                self.next_image_id += 1;

                self.entries.insert(image_id, AtlasEntry { rect });

                Some((image_id, rect))
            } else {
                None // Atlas is full
            }
        }
    }

    /// Reclaim the entire atlas: drop every entry and rewind the shelf cursor.
    ///
    /// The shelf packer is append-only — once `allocate` walks the cursor to the
    /// bottom-right it can never reuse a freed slot, so a long-lived atlas
    /// eventually fills with stale entries and `allocate` returns `None`
    /// forever. `reset` is the freeing mechanism: it clears `entries` and
    /// rewinds the cursor so the GPU texture (reused as-is) can be re-packed
    /// from scratch.
    ///
    /// # Invalidates outstanding rects
    ///
    /// Every [`AtlasRect`] / `image_id` handed out by `allocate` before this
    /// call is invalidated — the regions they point at will be overwritten by
    /// future uploads. Callers that cache atlas UVs (e.g. `TextureCache`) MUST
    /// drop those cached entries in the same step. Old pixels are not cleared;
    /// they become garbage that the next `upload_image` overwrites.
    pub(crate) fn reset(&mut self) {
        self.entries.clear();
        self.current_shelf_y = 0;
        self.current_shelf_height = 0;
        self.current_x = 0;
        self.next_image_id = 1;
    }

    /// Upload image data to the atlas and zero the surrounding gutter strips.
    ///
    /// After writing the image pixels the method clears the right and bottom
    /// [`GUTTER`] strips to transparent zeros. This prevents bilinear filtering
    /// from bleeding a neighbor's color into this image's edge without distorting
    /// the per-pixel sampling grid (cf. the UV boundary note on [`AtlasRect::uv_coords`]).
    ///
    /// # Arguments
    ///
    /// * `queue` - GPU queue
    /// * `image_id` - Image ID from allocate()
    /// * `data` - Image data (RGBA8, `width * height * 4` bytes)
    pub(crate) fn upload_image(&self, queue: &Queue, image_id: u32, data: &[u8]) {
        if let Some(entry) = self.entries.get(&image_id) {
            let rect = entry.rect;

            // --- Write the image pixels ---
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
                    bytes_per_row: Some(rect.width * 4), // RGBA8
                    rows_per_image: Some(rect.height),
                },
                Extent3d {
                    width: rect.width,
                    height: rect.height,
                    depth_or_array_layers: 1,
                },
            );

            // --- Clear right gutter strip: GUTTER × rect.height at (rect.x+rect.width, rect.y) ---
            //
            // `allocate` reserved rect.width + GUTTER columns so this write stays
            // within the atlas bounds even at the right edge of a shelf.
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

            // --- Clear bottom gutter strip: (rect.width + GUTTER) × GUTTER at (rect.x, rect.y+rect.height) ---
            //
            // The bottom strip spans the full footprint width (image + right gutter)
            // so the corner texel shared by both strips is also zeroed.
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
    }

    // The `get_entry(image_id)` and `texture()` getters were deleted.
    // Workspace grep returned zero callers for either; the entries
    // `FxHashMap` is queried internally via `insert_image` / `pack_image`
    // paths, and the texture is consumed exclusively through
    // `create_view()` (live). `Texture` is wgpu's own type so the
    // alternative `&self.texture` accessor is trivial to reintroduce if
    // a future consumer needs direct access.

    /// Create a [`wgpu::TextureView`] for the atlas texture.
    ///
    /// The view covers the entire atlas and is suitable for binding to a
    /// render pipeline so that all atlas-backed images can be drawn in a
    /// single instanced draw call.
    #[must_use]
    pub(crate) fn shared_view(&self) -> wgpu::TextureView {
        self.view.clone()
    }

    /// Get atlas dimensions
    #[must_use]
    pub(crate) const fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// Calculate atlas utilization (0.0 - 1.0)
    #[must_use]
    pub(crate) fn utilization(&self) -> f32 {
        let mut used_pixels = 0u32;

        for entry in self.entries.values() {
            used_pixels += entry.rect.width * entry.rect.height;
        }

        let total_pixels = self.width * self.height;
        used_pixels as f32 / total_pixels as f32
    }

    /// Calculate atlas occupancy in permille (`0..=1000`).
    #[must_use]
    pub(crate) fn occupancy_permille(&self) -> u16 {
        let total_pixels = u64::from(self.width) * u64::from(self.height);
        if total_pixels == 0 {
            return 0;
        }
        let mut used_pixels = 0u64;
        for entry in self.entries.values() {
            used_pixels = used_pixels
                .saturating_add(u64::from(entry.rect.width) * u64::from(entry.rect.height));
        }
        u16::try_from((used_pixels.saturating_mul(1000) / total_pixels).min(1000)).unwrap_or(1000)
    }
}
