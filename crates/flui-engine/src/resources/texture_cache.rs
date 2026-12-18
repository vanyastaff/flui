//! The GPU textures of decoded and compressed images, keyed by the identity of
//! the image's pixel allocation ([`TextureKey`]), so an image drawn again is
//! not uploaded again.
//!
//! Small uncompressed non-mipmapped RGBA8 images (`<= 256x256`) pack into a
//! multi-page dynamic `etagere::AtlasAllocator` (`atlas_pages`) with individual
//! slot deallocation on eviction; an `Rgba16Float` image never packs and gets a
//! standalone texture of its format. Nor does an image with an `ImageRange` other
//! than SDR: its entry also holds the range's parameters and, for a gain map, the
//! map's texture ([`ImageRangeBinding`], ADR-0477 §2), charged to the entry's
//! size. A decoded image drawn at `FilterQuality::Medium`
//! or `High` gets a standalone texture whose mip chain [`GpuMipmapGenerator`]
//! generates once, charged to the cache's budget at four thirds of its level
//! zero; a cache rebuilt for a new device generates it again on the next such
//! draw. `KTX 2.0` images upload their own levels, native
//! `BC1`/`BC3`/`BC5`/`BC7`/`ETC2`/`ASTC 4x4` blocks directly to VRAM when the
//! device advertises the corresponding compression feature. Otherwise each level
//! decodes to `RGBA8` for the upload and is dropped after it (ADR-0474); an image
//! whose levels do not decode is refused once, and the refusal stays among the
//! [`MAX_REFUSALS`] most recently drawn of them, whichever slot of the context
//! draws (`TextureCache::refused`).
//!
//! A decoded image wider or taller than the device's texture side is uploaded
//! as a grid of tiles with a [`TILE_APRON`] each (ADR-0457 §3), one entry whose
//! bytes are every tile's: an image draw reads it tile by tile; a draw that
//! samples an image as one texture is answered
//! [`TextureLoadError::Oversized`].
//!
//! Over its byte budget the cache evicts by size, not by age: at a frame's end it
//! drops the textures that frame did not draw, the largest first, until the
//! overshoot is freed (`TextureCache::evict_over_budget`).

use std::sync::Arc;

use flui_foundation::memory::MemoryPressureLevel;
use flui_painting::paint::{
    Image, ImageContent, ImagePixels, ImageRange, Ktx2DecodeError, Ktx2Format, Ktx2Image,
};
use rustc_hash::FxHashMap;
use wgpu::{
    Device, Extent3d, Origin3d, Queue, TexelCopyBufferLayout, TexelCopyTextureInfo,
    TextureDescriptor, TextureDimension, TextureFormat, TextureUsages, TextureView,
};

use super::image_range::ImageRangeBinding;
use super::mipmap::GpuMipmapGenerator;
use super::small_lru::SmallLru;

/// The texture format of an image within sRGB ([`ImagePixels::Rgba8`]).
pub(crate) const IMAGE_TEXTURE_FORMAT: TextureFormat = TextureFormat::Rgba8Unorm;
/// The texture format of an image wider than sRGB ([`ImagePixels::Rgba16Float`],
/// ADR-0470 §3): filterable in core WebGPU, and never packed into the RGBA8 atlas.
pub(crate) const WIDE_IMAGE_TEXTURE_FORMAT: TextureFormat = TextureFormat::Rgba16Float;

/// Maximum `2048x2048` dynamic atlas pages kept before falling back to standalone textures.
const MAX_ATLAS_PAGES: usize = 4;

/// The texture of an image a draw reads: the image's identity, whether its mip chain
/// is read, and which tile of a tiled image ([`TileGrid`]); `0` for an image of one
/// texture. The cache keeps one entry per image and chain, under tile `0`, so the
/// tiles of an image are charged and evicted together; a draw's key names its tile,
/// so each tile binds and batches as a texture of its own.
#[derive(Debug, Clone)]
pub(crate) struct TextureKey {
    image: Image,
    mipmapped: bool,
    tile: u32,
}

impl PartialEq for TextureKey {
    fn eq(&self, other: &Self) -> bool {
        self.image.data_ptr() == other.image.data_ptr()
            && self.mipmapped == other.mipmapped
            && self.tile == other.tile
    }
}

impl Eq for TextureKey {}

impl std::hash::Hash for TextureKey {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.image.data_ptr().hash(state);
        self.mipmapped.hash(state);
        self.tile.hash(state);
    }
}

impl TextureKey {
    /// The key of tile `tile` of this key's image.
    #[must_use]
    pub(crate) fn with_tile(&self, tile: u32) -> Self {
        Self {
            image: self.image.clone_handle(),
            mipmapped: self.mipmapped,
            tile,
        }
    }

    /// The tile this key names: `0` for an image of one texture.
    #[must_use]
    pub(crate) const fn tile(&self) -> u32 {
        self.tile
    }

    /// The key of the cache entry that holds this key's texture: tile `0`.
    fn entry(&self) -> std::borrow::Cow<'_, Self> {
        if self.tile == 0 {
            std::borrow::Cow::Borrowed(self)
        } else {
            std::borrow::Cow::Owned(self.with_tile(0))
        }
    }

    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn from_image(image: &Image) -> Self {
        Self::with_options(image, false)
    }

    /// The key of `image`'s texture: a `KTX2` image has one texture, with the
    /// levels it carries; a decoded image has a one-level texture and, once
    /// `mip_chain` asks for it, a separate texture with a generated chain.
    pub(crate) fn with_options(image: &Image, mip_chain: bool) -> Self {
        Self {
            image: image.clone_handle(),
            mipmapped: match image.content() {
                // `mip_chain` is not read: a `KTX2` image builds no chain, so a
                // draw at any quality names this one key, and the refusal the
                // cache stores under it (`TextureCache::refused`) answers them all.
                ImageContent::Ktx2(ktx2) => ktx2.levels().len() > 1,
                _ => mip_chain,
            },
            tile: 0,
        }
    }
}

/// The texels each tile of a tiled image carries past its own on every side: two, the
/// reach of the 4x4 cubic past the texel it samples between (ADR-0457 §3). An inner edge's
/// apron holds the neighbouring tile's texels, an image edge's repeats the edge texel, so
/// a tap near a tile's edge reads what it would read in one texture.
pub(crate) const TILE_APRON: u32 = 2;

/// The tiles of a decoded image wider or taller than the device's texture side: a grid of
/// `side` by `side` regions of the image (the last of a row or column narrower), each a
/// texture of its own with a [`TILE_APRON`] around it. They are one entry of the cache,
/// charged and evicted together; a draw reads them as one texture each
/// ([`TextureKey::with_tile`]), through their one level.
#[derive(Debug)]
pub(crate) struct TileGrid {
    layout: TileLayout,
    /// One view per tile, row by row.
    views: Vec<TextureView>,
}

/// Where the tiles of a tiled image lie in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TileLayout {
    /// The side of each tile's own texels, its apron aside.
    pub side: u32,
    pub columns: u32,
    pub rows: u32,
    pub width: u32,
    pub height: u32,
}

impl TileLayout {
    /// The layout of a `width` by `height` image under textures of at most `max_side`
    /// texels a side; `None` where no tile fits its apron.
    fn try_new(width: u32, height: u32, max_side: u32) -> Option<Self> {
        let side = max_side
            .checked_sub(2 * TILE_APRON)
            .filter(|&side| side > 0)?;
        let columns = width.div_ceil(side);
        let rows = height.div_ceil(side);
        // Every tile's number fits its key.
        columns.checked_mul(rows)?;
        Some(Self {
            side,
            columns,
            rows,
            width,
            height,
        })
    }

    /// The image texels of tile `(column, row)`, `[x0, y0, x1, y1)`, its apron aside.
    #[must_use]
    pub(crate) fn texels(&self, column: u32, row: u32) -> [u32; 4] {
        let x0 = column * self.side;
        let y0 = row * self.side;
        [
            x0,
            y0,
            x0.saturating_add(self.side).min(self.width),
            y0.saturating_add(self.side).min(self.height),
        ]
    }

    /// The number of tile `(column, row)` in its key.
    #[must_use]
    pub(crate) const fn index(&self, column: u32, row: u32) -> u32 {
        row * self.columns + column
    }
}

impl TileGrid {
    #[must_use]
    pub(crate) const fn layout(&self) -> TileLayout {
        self.layout
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct AtlasSlotRef {
    pub page: usize,
    pub image_id: crate::resources::atlas::AtlasImageId,
}

#[derive(Debug)]
pub(crate) struct CachedTexture {
    pub view: TextureView,
    pub use_count: usize,
    pub drawn_last_frame: bool,
    pub size_bytes: usize,
    pub uv_rect: Option<[f32; 4]>,
    pub atlas_slot: Option<AtlasSlotRef>,
    pub mip_count: u32,
    /// `true` when the texture can be read by the hardware sampler through its levels
    /// (`textureSampleGrad`, then straight-to-premultiplied conversion, `source_mode = 3`):
    /// multi-level mip pyramids and block-compressed `KTX2` textures. Only a draw at
    /// `FilterQuality::Medium` or `High` reads them so; `Low` reads level zero with
    /// `textureLoad` software bilinear (`source_mode = 2`) and `None` its nearest texel.
    pub hardware_sampled: bool,
    /// The tiles of an image larger than the device's texture side; `view` is then the
    /// first tile's.
    pub tiles: Option<Box<TileGrid>>,
    /// The range of an HDR or gain-mapped image, with its map (ADR-0477 §2);
    /// `None` for an SDR image, which binds [`TextureCache::sdr_range`].
    pub range: Option<ImageRangeBinding>,
}

impl CachedTexture {
    fn new_standalone(
        view: TextureView,
        size_bytes: usize,
        mip_count: u32,
        hardware_sampled: bool,
    ) -> Self {
        Self {
            view,
            use_count: 1,
            drawn_last_frame: false,
            size_bytes,
            uv_rect: None,
            atlas_slot: None,
            mip_count,
            hardware_sampled,
            tiles: None,
            range: None,
        }
    }

    /// The view of tile `tile`: the texture's own for an image of one texture.
    #[must_use]
    pub(crate) fn tile_view(&self, tile: u32) -> Option<&TextureView> {
        match &self.tiles {
            Some(grid) => grid.views.get(usize::try_from(tile).ok()?),
            None => (tile == 0).then_some(&self.view),
        }
    }

    fn new_atlas(
        atlas_view: TextureView,
        width: u32,
        height: u32,
        uv_rect: [f32; 4],
        slot: AtlasSlotRef,
    ) -> Self {
        let size_bytes = width as usize * height as usize * 4;
        Self {
            view: atlas_view,
            use_count: 1,
            drawn_last_frame: false,
            size_bytes,
            uv_rect: Some(uv_rect),
            atlas_slot: Some(slot),
            mip_count: 1,
            hardware_sampled: false,
            tiles: None,
            range: None,
        }
    }

    #[must_use]
    pub(crate) const fn is_atlas_entry(&self) -> bool {
        self.atlas_slot.is_some()
    }

    #[must_use]
    pub(crate) fn atlas_page(&self) -> Option<usize> {
        self.atlas_slot.map(|s| s.page)
    }

    fn record_use(&mut self) {
        self.use_count += 1;
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct FrameMaintenance {
    pub evicted: usize,
    pub atlas_reset: bool,
}

/// Why the cache gave no texture for an image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum TextureLoadError {
    /// The image cannot become a texture on this device: an empty or
    /// oversized extent, or a buffer of the wrong length. Its caller reports it.
    Invalid(String),
    /// A decoded image wider or taller than the device's texture side, asked
    /// for as one texture. Only an image draw reads it, in tiles
    /// ([`TextureCache::load_tiled_image`]); a draw that samples an image as one
    /// texture (an image shader, a textured mesh, a 3D material) reports it.
    Oversized {
        width: u32,
        height: u32,
        max_side: u32,
    },
    /// A `KTX2` image whose levels do not decode for this device, which has
    /// not their format. The cache warned when it stored the refusal and
    /// answers this, without decoding again, while frames draw the image.
    Refused(Ktx2DecodeError),
}

impl std::fmt::Display for TextureLoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Invalid(reason) => f.write_str(reason),
            Self::Oversized {
                width,
                height,
                max_side,
            } => write!(
                f,
                "a {width}x{height} image exceeds the {max_side}-texel texture side; only an image draw tiles it"
            ),
            Self::Refused(error) => write!(f, "KTX2 image refused: {error}"),
        }
    }
}

/// The `KTX2` work the cache did since it was last asked: what a frame report
/// counts as `RasterCounters::ktx2_levels_decoded` and `ktx2_images_refused`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Ktx2Work {
    /// Levels decoded to `RGBA8` for an upload to a device without their format.
    pub levels_decoded: u64,
    /// Images refused because a level did not decode.
    pub images_refused: u64,
}

/// The refusals a cache keeps: the `KTX2` images most recently drawn among
/// those it refused.
///
/// A refusal's key holds a handle on its image, so the blocks of a refused
/// image the application has dropped stay alive until a newer refusal evicts
/// it or a `Critical` reclaim clears them all; the cap bounds what is kept
/// so. A refused image is a broken or unsupported asset, and 32 is more of
/// them than the frames of a context's slots name together in practice, so
/// each is refused and warned about once. Past 32, the least recently drawn
/// refusal goes, and that image is tried and warned about again when drawn.
pub(crate) const MAX_REFUSALS: usize = 32;

pub(crate) struct TextureCache {
    textures: FxHashMap<TextureKey, CachedTexture>,
    /// The refusals of the `KTX2` images whose levels did not decode for this
    /// device, the most recently drawn first. The cache serves every slot of
    /// its context, so no slot's frame end drops one: a refusal goes only by
    /// the cap or a `Critical` reclaim, and holds no device memory.
    refused: SmallLru<TextureKey, Ktx2DecodeError, MAX_REFUSALS>,
    ktx2_work: Ktx2Work,
    cache_hits: usize,
    cache_misses: usize,
    device: Arc<Device>,
    queue: Arc<Queue>,
    max_memory_bytes: usize,
    atlas_pages: Vec<crate::resources::atlas::TextureAtlas>,
    atlas_full: bool,
    bind_group_epoch: u64,
    mip_generator: Option<GpuMipmapGenerator>,
    pending_mipmaps: Vec<(wgpu::Texture, u32)>,
    /// Mip chains encoded since the cache was built: one per chained texture.
    mip_chains_encoded: usize,
    /// The largest texture side the cache uploads, `max_texture_dimension_2d`
    /// unless a test lowers it to tile a small image.
    max_side: u32,
    /// What a texture with no range binds: an SDR image, an atlas page, a
    /// layer, an external texture.
    sdr_range: ImageRangeBinding,
    /// A fault the next decoded `KTX2` upload raises on its thread as it
/// allocates, as wgpu raises a refusal of the allocation: only an error
/// window open on that thread keeps it.
#[cfg(test)]
    fault_next_decoded_upload: Option<(
        Arc<crate::device::frame_errors::FrameErrors>,
        flui_foundation::GpuFault,
    )>,
}

impl TextureCache {
    pub(crate) fn new(
        device: Arc<Device>,
        queue: Arc<Queue>,
        mip_generator: GpuMipmapGenerator,
    ) -> Self {
        let mip_generator = Some(mip_generator);
        let max_side = device.limits().max_texture_dimension_2d;
        let sdr_range = ImageRangeBinding::sdr(&device, &queue);
        Self {
        max_side,
        sdr_range,
        textures: FxHashMap::default(),
        refused: SmallLru::new(),
        ktx2_work: Ktx2Work::default(),
        cache_hits: 0,
        cache_misses: 0,
        device,
        queue,
        max_memory_bytes: 100 * 1024 * 1024,
        atlas_pages: Vec::new(),
        atlas_full: false,
        bind_group_epoch: 0,
        mip_generator,
        pending_mipmaps: Vec::new(),
        mip_chains_encoded: 0,
        #[cfg(test)]
        fault_next_decoded_upload: None,
    }
    }

    /// Encodes any pending mipmap downsample blit passes onto the frame's active
    /// `FrameEncoder` before textures are sampled, preserving the single-submission contract.
    pub(crate) fn encode_pending_mipmaps(
        &mut self,
        encoder: &mut crate::frame::encoder::FrameEncoder,
    ) {
        if self.pending_mipmaps.is_empty() {
            return;
        }
        if let Some(generator) = &self.mip_generator {
            encoder.with_debug_group("FLUI Mipmaps", |encoder| {
                for (texture, mip_count) in self.pending_mipmaps.drain(..) {
                    generator.encode(&self.device, encoder, &texture, mip_count);
                    self.mip_chains_encoded = self.mip_chains_encoded.saturating_add(1);
                }
            });
        } else {
            self.pending_mipmaps.clear();
        }
    }

    #[inline]
    pub(crate) fn bind_group_epoch(&self) -> u64 {
        self.bind_group_epoch
    }

    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn has_atlas_texture(&self) -> bool {
        !self.atlas_pages.is_empty()
    }

    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn mip_chains_encoded(&self) -> usize {
        self.mip_chains_encoded
    }

    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn set_max_memory_bytes(&mut self, max_bytes: usize) {
        self.max_memory_bytes = max_bytes;
    }

    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn textures_contains_test(&self, id: &TextureKey) -> bool {
        self.textures.contains_key(id)
    }

    /// Uploads no texture wider or taller than `side` from now on, below the
    /// device's limit, so a small image is drawn in tiles.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn set_max_side(&mut self, side: u32) {
        self.max_side = side.min(self.device.limits().max_texture_dimension_2d);
    }

    /// How many entries the cache holds, a tiled image's tiles counting once.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn entries(&self) -> usize {
        self.textures.len()
    }

    /// Whether `image` is drawn in tiles: decoded pixels wider or taller than
    /// the largest texture side. A `KTX2` image is never tiled, and neither is
    /// one with a range: its map is sampled at the whole image's coordinates,
    /// which a tile's do not give, so its upload is refused as too large
    /// (ADR-0457 §3).
    pub(crate) fn needs_tiles(&self, image: &Image) -> bool {
        matches!(image.content(), ImageContent::Pixels { .. })
            && matches!(image.range(), ImageRange::Sdr)
            && (image.width() > self.max_side || image.height() > self.max_side)
    }

    /// Loads `image`, which [`Self::needs_tiles`], as a grid of tiles with an
    /// apron each (ADR-0457 §3), one entry of the cache under the key of its
    /// level zero. Tiles carry no mip chain.
    pub(crate) fn load_tiled_image(
        &mut self,
        image: &Image,
    ) -> Result<&CachedTexture, TextureLoadError> {
        let key = TextureKey::with_options(image, false);
        if self.textures.contains_key(&key) {
            self.cache_hits += 1;
            let entry = self
                .textures
                .get_mut(&key)
                .expect("BUG: TextureCache entry verified by contains_key must exist");
            entry.record_use();
            return Ok(entry);
        }
        let ImageContent::Pixels { bytes, .. } = image.content() else {
            return Err(TextureLoadError::Invalid(
                "only decoded pixels are drawn in tiles".to_string(),
            ));
        };
        self.cache_misses += 1;
        let cached = self
            .upload_tiles(image, bytes)
            .map_err(TextureLoadError::Invalid)?;
        Ok(self.textures.entry(key).or_insert(cached))
    }

    /// Uploads each tile of `image`'s pixels `data` with its apron: an inner
    /// edge's apron copies the neighbouring texels, an image edge's repeats the
    /// edge texel, as the clamp of one texture would read it.
    fn upload_tiles(&self, image: &Image, data: &[u8]) -> Result<CachedTexture, String> {
        let (width, height) = (image.width(), image.height());
        let pixels = image.pixels();
        let format = match pixels {
            ImagePixels::Rgba8 => IMAGE_TEXTURE_FORMAT,
            ImagePixels::Rgba16Float => WIDE_IMAGE_TEXTURE_FORMAT,
            other => return Err(format!("no texture format uploads {other:?} pixels")),
        };
        let bytes_per_pixel = pixels.bytes_per_pixel();
        let expected = (width as usize)
            .checked_mul(height as usize)
            .and_then(|count| count.checked_mul(bytes_per_pixel))
            .ok_or_else(|| format!("byte count overflow for {width}x{height}"))?;
        if data.len() != expected || width == 0 || height == 0 {
            return Err(format!(
                "invalid tiled image: {width}x{height} with {} bytes",
                data.len()
            ));
        }
        let layout = TileLayout::try_new(width, height, self.max_side).ok_or_else(|| {
            format!(
                "a texture side of {} holds no tile with its apron",
                self.max_side
            )
        })?;
        let row_bytes = width as usize * bytes_per_pixel;
        let mut views = Vec::with_capacity((layout.columns * layout.rows) as usize);
        let mut size_bytes = 0usize;
        let mut staging = Vec::new();
        for row in 0..layout.rows {
            for column in 0..layout.columns {
                let [x0, y0, x1, y1] = layout.texels(column, row);
                let tile_width = x1 - x0 + 2 * TILE_APRON;
                let tile_height = y1 - y0 + 2 * TILE_APRON;
                staging.clear();
                staging.reserve(tile_width as usize * tile_height as usize * bytes_per_pixel);
                for ty in 0..tile_height {
                    let source_y = (i64::from(y0) + i64::from(ty) - i64::from(TILE_APRON))
                        .clamp(0, i64::from(height) - 1)
                        as usize;
                    let source_row = &data[source_y * row_bytes..(source_y + 1) * row_bytes];
                    for tx in 0..tile_width {
                        let source_x = (i64::from(x0) + i64::from(tx) - i64::from(TILE_APRON))
                            .clamp(0, i64::from(width) - 1)
                            as usize;
                        staging.extend_from_slice(
                            &source_row
                                [source_x * bytes_per_pixel..(source_x + 1) * bytes_per_pixel],
                        );
                    }
                }
                let extent = Extent3d {
                    width: tile_width,
                    height: tile_height,
                    depth_or_array_layers: 1,
                };
                let texture = self.device.create_texture(&TextureDescriptor {
                    label: Some("Cached Image Tile"),
                    size: extent,
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: TextureDimension::D2,
                    format,
                    usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
                    view_formats: &[],
                    texture_binding_view_dimension: None,
                });
                self.queue.write_texture(
                    TexelCopyTextureInfo {
                        texture: &texture,
                        mip_level: 0,
                        origin: Origin3d::ZERO,
                        aspect: wgpu::TextureAspect::All,
                    },
                    &staging,
                    TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(
                            tile_width
                                * u32::try_from(bytes_per_pixel)
                                    .expect("BUG: a pixel takes at most 8 bytes"),
                        ),
                        rows_per_image: Some(tile_height),
                    },
                    extent,
                );
                size_bytes = size_bytes.saturating_add(staging.len());
                views.push(texture.create_view(&wgpu::TextureViewDescriptor::default()));
            }
        }
        let first = views
            .first()
            .cloned()
            .expect("BUG: a non-empty image has at least one tile");
        let mut cached = CachedTexture::new_standalone(first, size_bytes, 1, false);
        cached.tiles = Some(Box::new(TileGrid { layout, views }));
        Ok(cached)
    }

    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn refusals_kept(&self) -> usize {
        self.refused.len()
    }

    /// The next `KTX2` image decoded for its upload raises `fault` into
    /// `errors` as its texture is allocated.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn fault_next_decoded_upload(
        &mut self,
        errors: Arc<crate::device::frame_errors::FrameErrors>,
        fault: flui_foundation::GpuFault,
    ) {
        self.fault_next_decoded_upload = Some((errors, fault));
    }

    /// Loads `image` into the GPU texture cache: a `KTX2` image with its own
    /// levels, a decoded one as one level or, when `mip_chain` asks for it, as
    /// a standalone texture whose chain [`Self::encode_pending_mipmaps`]
    /// generates once. The chained texture is keyed apart from the one-level
    /// entry ([`TextureKey::with_options`]), so an image drawn only without the
    /// chain never pays for it, and both can coexist within one frame and across
    /// `RecordingCache`.
    ///
    /// A `KTX2` image whose levels do not decode for this device is refused
    /// once: the refusal is stored under its key, warned and counted, and the
    /// draws that name the image, from any slot, answer
    /// [`TextureLoadError::Refused`] while it stays among the
    /// [`MAX_REFUSALS`] most recently drawn refusals.
    pub(crate) fn load_image_with_options(
        &mut self,
        image: &Image,
        mip_chain: bool,
    ) -> Result<&CachedTexture, TextureLoadError> {
        // Before the lookup: the entry of a tiled image is its tiles, which a
        // read of one texture would take for the whole image.
        if self.needs_tiles(image) {
            return Err(TextureLoadError::Oversized {
                width: image.width(),
                height: image.height(),
                max_side: self.max_side,
            });
        }
        let key = TextureKey::with_options(image, mip_chain);
        let wants_mipmaps = key.mipmapped;

        if self.textures.contains_key(&key) {
            self.cache_hits += 1;
            let entry = self
                .textures
                .get_mut(&key)
                .expect("BUG: TextureCache entry verified by contains_key must exist");
            entry.record_use();
            return Ok(entry);
        }

        match image.content() {
            // A `KTX2` image carries no range (`Image::try_with_range` refuses
            // one): its entry is charged its blocks alone.
            ImageContent::Ktx2(ktx2) => {
                if let Some(&mut error) = self.refused.get(&key) {
                    return Err(TextureLoadError::Refused(error));
                }
                self.cache_misses += 1;
                match self.upload_ktx2_texture(ktx2) {
                    Ok(cached) => Ok(self.textures.entry(key).or_insert(cached)),
                    Err(TextureLoadError::Refused(error)) => {
                        self.ktx2_work.images_refused =
                            self.ktx2_work.images_refused.saturating_add(1);
                        self.refused.insert(key, error);
                        // Last: the refusal stands if a subscriber panics.
                        tracing::warn!(
                            event = "ktx2_image_refused",
                            width = ktx2.width(),
                            height = ktx2.height(),
                            %error,
                            "a KTX2 image draws nothing on this device"
                        );
                        Err(TextureLoadError::Refused(error))
                    }
                    Err(error) => Err(error),
                }
            }
            // An image wider than sRGB is never packed into the RGBA8 atlas, and
            // neither is one with a range, whose map covers its own texture: its
            // entry is charged its pixels, its map and its range's parameters.
            ImageContent::Pixels { bytes, .. }
                if wants_mipmaps
                    || image.pixels() != ImagePixels::Rgba8
                    || !matches!(image.range(), ImageRange::Sdr) =>
            {
                self.cache_misses += 1;
                let cached = self
                    .upload_standalone(image, bytes, wants_mipmaps)
                    .map_err(TextureLoadError::Invalid)?;
                let cached = self.with_range(cached, image);
                Ok(self.textures.entry(key).or_insert(cached))
            }
            ImageContent::Pixels { bytes, .. } => self
                .load_from_rgba(key, image.width(), image.height(), bytes)
                .map_err(TextureLoadError::Invalid),
            _ => Err(TextureLoadError::Invalid(
                "an image form this engine does not upload".to_string(),
            )),
        }
    }

    /// `cached` with the range of `image` uploaded beside it: the map is a
    /// second plane of the entry, under its key and charged to its size.
    fn with_range(&self, mut cached: CachedTexture, image: &Image) -> CachedTexture {
        if let Some((range, map_bytes)) =
            ImageRangeBinding::upload(&self.device, &self.queue, image.range(), &self.sdr_range)
        {
            cached.size_bytes = cached.size_bytes.saturating_add(map_bytes);
            cached.range = Some(range);
        }
        cached
    }

    /// What a texture with no range binds at group 1, bindings 3 and 4.
    pub(crate) fn sdr_range(&self) -> &ImageRangeBinding {
        &self.sdr_range
    }

    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn load_image(&mut self, image: &Image) -> Result<&CachedTexture, TextureLoadError> {
        self.load_image_with_options(image, false)
    }

    /// The `KTX2` work done since the last call: levels decoded for an upload
    /// and images refused.
    pub(crate) fn take_ktx2_work(&mut self) -> Ktx2Work {
        std::mem::take(&mut self.ktx2_work)
    }

    fn validate_rgba_extent(
        &self,
        width: u32,
        height: u32,
        data_len: usize,
    ) -> Result<usize, String> {
        self.validate_extent(width, height, data_len, ImagePixels::Rgba8)
    }

    /// The byte size of a `width` by `height` texture of `pixels`, once its extent
    /// fits the device and `data_len` holds exactly its pixels.
    fn validate_extent(
        &self,
        width: u32,
        height: u32,
        data_len: usize,
        pixels: ImagePixels,
    ) -> Result<usize, String> {
        if width == 0 || height == 0 {
            return Err(format!(
                "invalid zero RGBA texture dimensions {width}x{height}"
            ));
        }
        let max_dim = self.max_side;
        if width > max_dim || height > max_dim {
            return Err(format!(
                "RGBA texture dimensions {width}x{height} exceed the texture side ({max_dim})"
            ));
        }
        let expected_size = (width as usize)
            .checked_mul(height as usize)
            .and_then(|px| px.checked_mul(pixels.bytes_per_pixel()))
            .ok_or_else(|| format!("RGBA byte count overflow for {width}x{height}"))?;
        if data_len != expected_size {
            return Err(format!(
                "Invalid RGBA data size: expected {expected_size}, got {data_len}"
            ));
        }
        Ok(expected_size)
    }

    pub(crate) fn load_from_rgba(
        &mut self,
        id: TextureKey,
        width: u32,
        height: u32,
        data: &[u8],
    ) -> Result<&CachedTexture, String> {
        use std::collections::hash_map::Entry;

        let expected_size = self.validate_rgba_extent(width, height, data.len())?;

        match self.textures.entry(id) {
            Entry::Occupied(mut entry) => {
                self.cache_hits += 1;
                entry.get_mut().record_use();
                Ok(entry.into_mut())
            }
            Entry::Vacant(entry) => {
                self.cache_misses += 1;
                let queue = &self.queue;

                if crate::resources::atlas::fits_in_atlas(width, height) {
                    let mut packed: Option<(
                        usize,
                        crate::resources::atlas::AtlasImageId,
                        crate::resources::atlas::AtlasRect,
                    )> = None;
                    for (page_idx, page) in self.atlas_pages.iter_mut().enumerate() {
                        if let Some((image_id, rect)) = page.allocate(width, height) {
                            packed = Some((page_idx, image_id, rect));
                            break;
                        }
                    }
                    if packed.is_none() && self.atlas_pages.len() < MAX_ATLAS_PAGES {
                        let page_idx = self.atlas_pages.len();
                        let mut new_page = crate::resources::atlas::TextureAtlas::new(
                            &self.device,
                            crate::resources::atlas::ATLAS_DEFAULT_SIZE,
                            crate::resources::atlas::ATLAS_DEFAULT_SIZE,
                            IMAGE_TEXTURE_FORMAT,
                        );
                        if let Some((image_id, rect)) = new_page.allocate(width, height) {
                            packed = Some((page_idx, image_id, rect));
                        }
                        self.atlas_pages.push(new_page);
                    }

                    if let Some((page_idx, image_id, rect)) = packed {
                        let atlas = &self.atlas_pages[page_idx];
                        atlas.upload_image(queue, image_id, data);
                        let (atlas_w, atlas_h) = atlas.dimensions();
                        let (min_uv, max_uv) = rect.uv_coords(atlas_w, atlas_h);
                        let uv_rect = [min_uv[0], min_uv[1], max_uv[0], max_uv[1]];
                        let atlas_view = atlas.shared_view();
                        let cached_texture = CachedTexture::new_atlas(
                            atlas_view,
                            width,
                            height,
                            uv_rect,
                            AtlasSlotRef {
                                page: page_idx,
                                image_id,
                            },
                        );
                        return Ok(entry.insert(cached_texture));
                    }

                    self.atlas_full = true;
                }

                let texture = self.device.create_texture(&TextureDescriptor {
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
                    texture_binding_view_dimension: None,
                });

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
                Ok(entry.insert(CachedTexture::new_standalone(view, expected_size, 1, false)))
            }
        }
    }

    /// Uploads `image`'s pixels `data` as a texture of its own, outside the atlas:
    /// in the texture format of its pixels, with a generated mip chain when
    /// `mip_chain` asks.
    fn upload_standalone(
        &mut self,
        image: &Image,
        data: &[u8],
        mip_chain: bool,
    ) -> Result<CachedTexture, String> {
        let (width, height) = (image.width(), image.height());
        let pixels = image.pixels();
        let format = match pixels {
            ImagePixels::Rgba8 => IMAGE_TEXTURE_FORMAT,
            ImagePixels::Rgba16Float => WIDE_IMAGE_TEXTURE_FORMAT,
            other => return Err(format!("no texture format uploads {other:?} pixels")),
        };
        let expected_size = self.validate_extent(width, height, data.len(), pixels)?;
        let mip_count = if mip_chain {
            width.max(height).ilog2() + 1
        } else {
            1
        };
        let mut usage = TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST;
        if mip_count > 1 {
            usage |= TextureUsages::RENDER_ATTACHMENT;
        }
        let texture = self.device.create_texture(&TextureDescriptor {
            label: Some("Cached Standalone Texture"),
            size: Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: mip_count,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format,
            usage,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });

        let bytes_per_pixel =
            u32::try_from(pixels.bytes_per_pixel()).expect("BUG: a pixel takes at most 8 bytes");
        self.queue.write_texture(
            TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            data,
            TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(bytes_per_pixel * width),
                rows_per_image: Some(height),
            },
            Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );

        if self.mip_generator.is_some() && mip_count > 1 {
            self.pending_mipmaps.push((texture.clone(), mip_count));
        }

        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let size_bytes = if mip_count > 1 {
            expected_size.saturating_add(expected_size / 3)
        } else {
            expected_size
        };
        Ok(CachedTexture::new_standalone(
            view,
            size_bytes,
            mip_count,
            mip_count > 1,
        ))
    }

    /// Uploads `ktx2`'s blocks where the device has their format, and
    /// otherwise each level decoded to `RGBA8`, one at a time, each dropped
    /// once it is written. The extent is checked against the device before
    /// anything is decoded.
    fn upload_ktx2_texture(&mut self, ktx2: &Ktx2Image) -> Result<CachedTexture, TextureLoadError> {
        if ktx2.width() == 0 || ktx2.height() == 0 || ktx2.levels().is_empty() {
            return Err(TextureLoadError::Invalid(
                "invalid empty KTX2 dimensions or mip chain".to_string(),
            ));
        }
        // A `KTX2` image is never tiled: its blocks would need an apron of
        // whole blocks per tile.
        let max_dim = self.max_side;
        if ktx2.width() > max_dim || ktx2.height() > max_dim {
            return Err(TextureLoadError::Invalid(
                "KTX2 dimensions exceed the texture side".to_string(),
            ));
        }

        let native_format = ktx2_native_format(ktx2, self.device.features());

        let (bw, bh) = ktx2.format().block_dimensions();
        // WebGPU requires compressed texture base dimensions to be multiples of block size.
        let base_aligned = ktx2.width().is_multiple_of(bw) && ktx2.height().is_multiple_of(bh);

        if let Some(gpu_format) = native_format
            && base_aligned
        {
            let levels = ktx2.levels();
            // Upload every mip level at its physical block-aligned extent:
            // WebGPU requires `write_texture` sizes on compressed textures to
            // be multiples of `(bw, bh)`.
            let mip_count = levels.len() as u32;
            let texture = self.device.create_texture(&TextureDescriptor {
                label: Some("Cached KTX2 Compressed Texture"),
                size: Extent3d {
                    width: ktx2.width(),
                    height: ktx2.height(),
                    depth_or_array_layers: 1,
                },
                mip_level_count: mip_count,
                sample_count: 1,
                dimension: TextureDimension::D2,
                format: gpu_format,
                usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
                view_formats: &[],
                texture_binding_view_dimension: None,
            });

            let block_bytes = ktx2.format().block_bytes();
            let mut total_bytes = 0usize;
            for (mip_idx, level) in levels.iter().enumerate() {
                let phys_w = level.width().div_ceil(bw) * bw;
                let phys_h = level.height().div_ceil(bh) * bh;
                let blocks_x = phys_w / bw;
                let blocks_y = phys_h / bh;
                self.queue.write_texture(
                    TexelCopyTextureInfo {
                        texture: &texture,
                        mip_level: mip_idx as u32,
                        origin: Origin3d::ZERO,
                        aspect: wgpu::TextureAspect::All,
                    },
                    level.bytes(),
                    TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(blocks_x * block_bytes),
                        rows_per_image: Some(blocks_y),
                    },
                    Extent3d {
                        width: phys_w,
                        height: phys_h,
                        depth_or_array_layers: 1,
                    },
                );
                total_bytes += level.bytes().len();
            }

            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            return Ok(CachedTexture::new_standalone(
                view,
                total_bytes,
                mip_count,
                true,
            ));
        }

        // Software fallback for adapters lacking hardware block compression.
        // Level zero decodes before the texture is created, so a format this
        // build has no decoder for is refused without a GPU object; each
        // level's pixels live only until `write_texture` has copied them.
        let levels = ktx2.levels();
        let first = self.decode_ktx2_level(ktx2, 0)?;
        let mip_count = levels.len() as u32;
        let texture = self.device.create_texture(&TextureDescriptor {
            label: Some("Cached KTX2 Decoded Fallback Texture"),
            size: Extent3d {
                width: ktx2.width(),
                height: ktx2.height(),
                depth_or_array_layers: 1,
            },
            mip_level_count: mip_count,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format: IMAGE_TEXTURE_FORMAT,
            usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        #[cfg(test)]
        if let Some((errors, fault)) = self.fault_next_decoded_upload.take() {
            let _kept = errors.inject(fault);
        }

        let mut first = Some(first);
        let mut total_bytes = 0usize;
        for (mip_idx, level) in levels.iter().enumerate() {
            let rgba = match first.take() {
                Some(rgba) => rgba,
                None => self.decode_ktx2_level(ktx2, mip_idx)?,
            };
            self.queue.write_texture(
                TexelCopyTextureInfo {
                    texture: &texture,
                    mip_level: mip_idx as u32,
                    origin: Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                &rgba,
                TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(4 * level.width()),
                    rows_per_image: Some(level.height()),
                },
                Extent3d {
                    width: level.width(),
                    height: level.height(),
                    depth_or_array_layers: 1,
                },
            );
            total_bytes = total_bytes.saturating_add(rgba.len());
        }

        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        Ok(CachedTexture::new_standalone(
            view,
            total_bytes,
            mip_count,
            mip_count > 1,
        ))
    }

    /// `ktx2`'s level `level` as `RGBA8`, counted in [`Ktx2Work::levels_decoded`].
    fn decode_ktx2_level(
        &mut self,
        ktx2: &Ktx2Image,
        level: usize,
    ) -> Result<Vec<u8>, TextureLoadError> {
        let rgba = ktx2
            .decode_level_rgba8(level)
            .map_err(TextureLoadError::Refused)?;
        self.ktx2_work.levels_decoded = self.ktx2_work.levels_decoded.saturating_add(1);
        Ok(rgba)
    }

    /// The entry that holds `id`'s texture: for a tile, its image's entry,
    /// whose [`CachedTexture::tile_view`] gives the tile.
    pub(crate) fn get(&mut self, id: &TextureKey) -> Option<&CachedTexture> {
        if let Some(cached) = self.textures.get_mut(id.entry().as_ref()) {
            cached.record_use();
            self.cache_hits += 1;
            Some(cached)
        } else {
            None
        }
    }

    pub(crate) fn memory_bytes(&self) -> usize {
        self.textures.values().map(|t| t.size_bytes).sum()
    }

    /// Evicts unused textures when total memory exceeds the budget, returning
    /// freed atlas slots individually to `etagere::AtlasAllocator`.
    pub(crate) fn evict_over_budget(&mut self) -> usize {
        let current = self.memory_bytes();
        if current <= self.max_memory_bytes {
            return 0;
        }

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
            if let Some(removed) = self.textures.remove(&id)
                && let Some(slot) = removed.atlas_slot
                && let Some(page) = self.atlas_pages.get_mut(slot.page)
            {
                page.deallocate(slot.image_id);
                self.atlas_full = false;
            }
            freed += size;
            evicted += 1;
            if freed >= overshoot {
                break;
            }
        }

        if evicted > 0 {
            self.bind_group_epoch = self.bind_group_epoch.saturating_add(1);
        }
        evicted
    }

    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn evict_entry(&mut self, id: &TextureKey) -> bool {
        let Some(removed) = self.textures.remove(id.entry().as_ref()) else {
            return false;
        };
        if let Some(slot) = removed.atlas_slot
            && let Some(page) = self.atlas_pages.get_mut(slot.page)
        {
            page.deallocate(slot.image_id);
            self.atlas_full = false;
        }
        self.bind_group_epoch = self.bind_group_epoch.saturating_add(1);
        true
    }

    pub(crate) fn reset_use_counters(&mut self) {
        for texture in self.textures.values_mut() {
            texture.drawn_last_frame = texture.use_count > 0;
            texture.use_count = 0;
        }
    }

    pub(crate) fn reclaim(&mut self, level: MemoryPressureLevel) {
        self.bind_group_epoch = self.bind_group_epoch.saturating_add(1);
        if level == MemoryPressureLevel::Moderate {
            self.textures.retain(|_, texture| {
                texture.is_atlas_entry() || texture.drawn_last_frame || texture.use_count > 0
            });
        } else {
            self.textures.clear();
            self.textures.shrink_to_fit();
            // Each refusal's key holds its image's blocks.
            self.refused.clear();
            self.atlas_pages.clear();
            self.atlas_pages.shrink_to_fit();
            self.pending_mipmaps.clear();
            self.pending_mipmaps.shrink_to_fit();
            self.atlas_full = false;
        }
    }

    #[cfg(test)]
    pub(crate) fn mark_atlas_full(&mut self) {
        self.atlas_full = true;
    }

    fn maybe_reset_atlas(&mut self) -> bool {
        if !self.atlas_full {
            return false;
        }
        let has_stale = self
            .textures
            .values()
            .any(|t| t.is_atlas_entry() && t.use_count == 0);
        if !has_stale {
            return false;
        }
        // Individual deallocation of unused atlas slots first; if all pages had
        // stale entries under `atlas_full`, drop stale entries and return their
        // `etagere` rectangles without evicting active icons, or reset when empty!
        let pages = &mut self.atlas_pages;
        self.textures.retain(|_, t| {
            if let Some(slot) = t.atlas_slot
                && t.use_count == 0
            {
                if let Some(page) = pages.get_mut(slot.page) {
                    page.deallocate(slot.image_id);
                }
                return false;
            }
            true
        });
        for page in &mut self.atlas_pages {
            if page.is_empty() {
                page.reset();
            }
        }
        self.atlas_full = false;
        self.bind_group_epoch = self.bind_group_epoch.saturating_add(1);
        true
    }

    pub(crate) fn end_frame_maintenance(&mut self) -> FrameMaintenance {
        let atlas_reset = self.maybe_reset_atlas();
        let evicted = self.evict_over_budget();
        self.reset_use_counters();
        FrameMaintenance {
            evicted,
            atlas_reset,
        }
    }

    #[must_use]
    pub(crate) fn atlas_occupancy_permille(&self) -> u16 {
        self.atlas_pages
            .iter()
            .map(super::atlas::TextureAtlas::occupancy_permille)
            .max()
            .unwrap_or(0)
    }
}

/// The texture format `ktx2`'s blocks upload to unchanged on a device with `features`, or
/// `None` where they decode to `RGBA8` on the CPU. An sRGB format uploads to its linear twin:
/// image textures hold sRGB-encoded bytes and sample them as such
/// ([`IMAGE_TEXTURE_FORMAT`]).
///
/// wgpu has no `BC1` RGB format. `BC1` RGB and RGBA differ in one texel only: index `3` of a
/// block in 3-colour mode (`color0 <= color1`) decodes opaque black in RGB and transparent
/// black in RGBA. A `BC1` RGB image none of whose blocks selects that texel uploads as
/// `Bc1RgbaUnorm`; one that does decodes on the CPU, which keeps the black opaque.
pub(crate) fn ktx2_native_format(
    ktx2: &Ktx2Image,
    features: wgpu::Features,
) -> Option<TextureFormat> {
    let bc = features.contains(wgpu::Features::TEXTURE_COMPRESSION_BC);
    match ktx2.format() {
        Ktx2Format::Rgba8Unorm | Ktx2Format::Rgba8Srgb => Some(TextureFormat::Rgba8Unorm),
        Ktx2Format::Bc1RgbUnorm | Ktx2Format::Bc1RgbSrgb
            if bc && !bc1_selects_transparent_black(ktx2) =>
        {
            Some(TextureFormat::Bc1RgbaUnorm)
        }
        Ktx2Format::Bc1RgbaUnorm | Ktx2Format::Bc1RgbaSrgb if bc => {
            Some(TextureFormat::Bc1RgbaUnorm)
        }
        Ktx2Format::Bc3RgbaUnorm | Ktx2Format::Bc3RgbaSrgb if bc => {
            Some(TextureFormat::Bc3RgbaUnorm)
        }
        Ktx2Format::Bc5RgUnorm if bc => Some(TextureFormat::Bc5RgUnorm),
        Ktx2Format::Bc7RgbaUnorm | Ktx2Format::Bc7RgbaSrgb if bc => {
            Some(TextureFormat::Bc7RgbaUnorm)
        }
        Ktx2Format::Etc2Rgba8Unorm | Ktx2Format::Etc2Rgba8Srgb
            if features.contains(wgpu::Features::TEXTURE_COMPRESSION_ETC2) =>
        {
            Some(TextureFormat::Etc2Rgba8Unorm)
        }
        Ktx2Format::Astc4x4RgbaUnorm | Ktx2Format::Astc4x4RgbaSrgb
            if features.contains(wgpu::Features::TEXTURE_COMPRESSION_ASTC) =>
        {
            Some(TextureFormat::Astc {
                block: wgpu::AstcBlock::B4x4,
                channel: wgpu::AstcChannel::Unorm,
            })
        }
        _ => None,
    }
}

/// Whether a block of any level of a `BC1` image selects index `3` in 3-colour mode, the texel
/// `BC1` RGB decodes opaque and `BC1` RGBA transparent.
fn bc1_selects_transparent_black(ktx2: &Ktx2Image) -> bool {
    ktx2.levels().iter().any(|level| {
        level.bytes().as_chunks::<8>().0.iter().any(|block| {
            let color0 = u16::from_le_bytes([block[0], block[1]]);
            let color1 = u16::from_le_bytes([block[2], block[3]]);
            let indices = u32::from_le_bytes([block[4], block[5], block[6], block[7]]);
            // Index 3 in a texel's two bits: both bits set.
            color0 <= color1 && (0..16).any(|texel| (indices >> (texel * 2)) & 0b11 == 0b11)
        })
    })
}
