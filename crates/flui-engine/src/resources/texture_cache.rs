//! The GPU textures of decoded and compressed images, keyed by the identity of
//! the image's pixel allocation ([`TextureKey`]), so an image drawn again is
//! not uploaded again.
//!
//! Small uncompressed RGBA8 images (`<= 256x256`) pack into pages of a dynamic
//! `etagere::AtlasAllocator` (`atlas_pages`) with individual slot deallocation
//! on eviction: the images drawn at `FilterQuality::None` and `Low` into pages of
//! one level, those drawn at `Medium` and `High` into pages of five
//! ([`PageLevels`], ADR-0501 §7). An `Rgba16Float` image never packs and gets a
//! standalone texture of its format. Nor does an image with an `ImageRange` other
//! than SDR: its entry also holds the range's parameters and, for a gain map, the
//! map's texture ([`ImageRangeBinding`], ADR-0477 §2), charged to the entry's
//! size. Nor does the image of an image shader, which the sampler tiles whole
//! ([`TextureKey::standalone`]). A larger decoded image drawn at `Medium`
//! or `High` gets a standalone texture whose mip chain [`GpuMipmapGenerator`]
//! generates once, charged at four thirds of its level zero; a cache rebuilt
//! for a new device generates it again on the next such draw. `KTX 2.0` images
//! upload their own levels, native `BC1`/`BC3`/`BC5`/`BC7`/`ETC2`/`ASTC 4x4`
//! blocks directly to VRAM when the device advertises the corresponding
//! compression feature. Otherwise each level decodes to `RGBA8` for the upload
//! and is dropped after it (ADR-0474); an image whose levels do not decode is
//! refused once, and the refusal stays among the [`MAX_REFUSALS`] most recently
//! drawn of them, whichever slot of the context draws (`TextureCache::refused`).
//!
//! An image wider or taller than the device's texture side is held as the levels of its
//! chain that fit it (ADR-0457 §3): a decoded one is averaged down to the first of them, a
//! `KTX2` one brings its own. Every reader draws from it as from the image; an image draw
//! that shows more of a decoded one takes a grid of tiles with a [`TILE_APRON`] each, one
//! entry whose bytes are every tile's.
//!
//! The cache is a cache-class holder of the memory ledger (ADR-0461): its
//! standalone textures at their bytes (eight a pixel for `Rgba16Float`) and
//! its atlas pages at theirs. The ledger's one order evicts the textures no
//! draw used longest. Each entry and each atlas page carries the
//! [`Generation`] of its placement (ADR-0461 §3): a recording that names an
//! entry splices only while the entry holds the generation it drew
//! ([`TextureCache::retain`]), a draw binds only that generation's texture
//! ([`TextureCache::get_at`]), and the replay drops the bindings of what
//! went ([`TextureCache::is_placed`]), so a bind group never keeps an
//! evicted texture alive.

use flui_foundation::ShortSort as _;
use std::{borrow::Cow, num::NonZeroU8, sync::Arc};

use flui_foundation::MemoryHolderKind;
use flui_painting::paint::{
    Image, ImageContent, ImagePixels, ImageRange, Ktx2DecodeError, Ktx2Format, Ktx2Image,
};
use rustc_hash::FxHashMap;
use wgpu::{
    Device, Extent3d, Origin3d, Queue, TexelCopyBufferLayout, TexelCopyTextureInfo,
    TextureDescriptor, TextureDimension, TextureFormat, TextureUsages, TextureView,
};

use super::atlas::{
    ATLAS_DEFAULT_SIZE, ATLAS_FIRST_LEVELS_SIZE, PageLevels, TextureAtlas, fits_in_atlas,
    whole_cells,
};
use super::generation::{Generation, GenerationMint, PageGeneration};
use super::image_range::ImageRangeBinding;
use super::memory::{
    DrawTick, DroppedBytes, EvictionResult, HolderReport, MemoryClass, MemoryHolder,
};
use super::mipmap::{GpuMipmapGenerator, PendingMipmaps};
use super::small_lru::SmallLru;
use flui_foundation::IdExhausted;

mod reduced;
mod rows;
mod tiles;

pub(crate) use reduced::{Mean, Reduction, TexelStorage, first_level, level_sides};
use rows::{alpha_uploaded, append_row, premultiply_rgba8, write_in_bands, write_with_repeats};
pub(crate) use tiles::{TILE_APRON, TileGrid, TileLayout};

/// The texture format of an image within sRGB ([`ImagePixels::Rgba8`]).
pub(crate) const IMAGE_TEXTURE_FORMAT: TextureFormat = TextureFormat::Rgba8Unorm;
/// The texture format of an image wider than sRGB ([`ImagePixels::Rgba16Float`],
/// ADR-0470 §3): filterable in core WebGPU, and never packed into the RGBA8 atlas.
pub(crate) const WIDE_IMAGE_TEXTURE_FORMAT: TextureFormat = TextureFormat::Rgba16Float;

/// Maximum dynamic atlas pages of each kind ([`PageLevels`]) kept before falling back to
/// standalone textures.
const MAX_ATLAS_PAGES: usize = 4;

/// The texture of an image a draw reads: the image's identity, whether its mip chain
/// is read, whether its texels are premultiplied, whether it holds no texel past the image's,
/// and which tile of a tiled image ([`TileGrid`]), `None` for the image's one texture. The
/// cache keeps one entry per image, chain, alpha, cutoff and place, and one for all its tiles, under tile
/// `0`, so the tiles of an image are charged and evicted together; a draw's key names its tile, so
/// each tile binds and batches as a texture of its own.
#[derive(Debug, Clone)]
pub(crate) struct TextureKey {
    image: Image,
    mipmapped: bool,
    /// Whether the reader takes the texels premultiplied ([`Self::drawn`]): the upload multiplies
    /// them but in blocks the device samples ([`Self::entry`]).
    premultiplied: bool,
    /// Whether the texture holds the image's texels and nothing past them, where a draw's
    /// ([`Self::drawn`]) lies in the atlas or in whole cells.
    own: bool,
    /// The least alpha of a texel that is there, for a cut-out, whose levels after the first hold how
    /// much of it is there ([`Self::cutout`]).
    cutoff: Option<NonZeroU8>,
    tile: Option<u32>,
}

impl PartialEq for TextureKey {
    fn eq(&self, other: &Self) -> bool {
        self.image.data_ptr() == other.image.data_ptr()
            && self.mipmapped == other.mipmapped
            && self.premultiplied == other.premultiplied
            && self.own == other.own
            && self.cutoff == other.cutoff
            && self.tile == other.tile
    }
}

impl Eq for TextureKey {}

impl std::hash::Hash for TextureKey {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.image.data_ptr().hash(state);
        self.mipmapped.hash(state);
        self.premultiplied.hash(state);
        self.own.hash(state);
        self.cutoff.hash(state);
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
            premultiplied: self.premultiplied,
            own: self.own,
            cutoff: self.cutoff,
            tile: Some(tile),
        }
    }

    /// The tile this key names, or `0` for the one texture of an image.
    #[must_use]
    pub(crate) fn tile(&self) -> u32 {
        self.tile.unwrap_or(0)
    }

    /// The key of the cache entry that holds this key's texture on a device with `features` and
    /// textures of `max_side`: the first tile for any; for blocks the device samples, which no
    /// upload multiplies, the texels as given; and for a decoded image past the side one entry
    /// for its readers at any quality, whose levels are those of its chain that fit, for a cut-out too:
    /// each holds the mean of its alpha, and none can be compared with a cutoff. A decoded
    /// image of a byte a channel has another for the readers of texels as given (ADR-0501 §1).
    fn entry(&self, features: wgpu::Features, max_side: u32) -> Cow<'_, Self> {
        let keeps_blocks = self.premultiplied
            && matches!(self.image.content(), ImageContent::Ktx2(ktx2)
                if ktx2.format().block_dimensions() != (1, 1)
                    && sampled_format(ktx2, features, max_side).is_some());
        let is_reduced = self.tile.is_none()
            && matches!(self.image.content(), ImageContent::Pixels { .. })
            && first_level(self.image_size(), max_side) > 0;
        let is_entry = matches!(self.tile, None | Some(0))
            && !keeps_blocks
            && (!is_reduced || (self.mipmapped && !self.own && self.cutoff.is_none()));
        if is_entry {
            return Cow::Borrowed(self);
        }
        Cow::Owned(Self {
            image: self.image.clone_handle(),
            mipmapped: self.mipmapped || is_reduced,
            premultiplied: self.premultiplied && !keeps_blocks,
            own: self.own && !is_reduced,
            cutoff: self.cutoff.filter(|_| !is_reduced),
            tile: self.tile.map(|_| 0),
        })
    }

    fn image_size(&self) -> [u32; 2] {
        [self.image.width(), self.image.height()]
    }

    /// The key a refusal of this key's image stands under: a level that does not decode does so
    /// for none of its readers.
    fn refusal(&self) -> Self {
        Self {
            image: self.image.clone_handle(),
            premultiplied: false,
            tile: None,
            ..*self
        }
    }

    /// The key a draw of `image` at level zero alone names.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn from_image(image: &Image) -> Self {
        Self::drawn(image, false)
    }

    /// The key of the texture a draw of `image` reads: its `RGBA8` texels premultiplied, so that
    /// the sampler interpolates them. A `KTX2` image has one texture, with the levels it carries,
    /// and is premultiplied but where the device samples its blocks; a decoded image has a
    /// one-level texture and, once `mip_chain` asks for it, a separate one with a chain, on an
    /// atlas page of levels or of its own.
    ///
    /// A chained one lies in whole cells ([`whole_cells`]), as on a page of levels: each of its
    /// first levels is then whole texels of level zero, and a crop has its own texels there.
    pub(crate) fn drawn(image: &Image, mip_chain: bool) -> Self {
        Self {
            premultiplied: match image.content() {
                ImageContent::Ktx2(ktx2) => !ktx2.is_opaque(),
                _ => image.pixels() == ImagePixels::Rgba8,
            },
            own: false,
            ..Self::as_given(image, mip_chain)
        }
    }

    /// Whether a draw's texture with a chain has texels past `image`'s own. One texel has no
    /// level after it.
    fn is_padded(image: &Image) -> bool {
        let sides = [image.width(), image.height()];
        matches!(image.content(), ImageContent::Pixels { .. })
            && matches!(image.range(), ImageRange::Sdr)
            && sides != [1, 1]
            && sides != sides.map(whole_cells)
    }

    /// Whether [`Self::drawn`] would put `image` on an atlas page.
    fn is_packed(image: &Image) -> bool {
        image.pixels() == ImagePixels::Rgba8
            && matches!(image.content(), ImageContent::Pixels { .. })
            && matches!(image.range(), ImageRange::Sdr)
            && fits_in_atlas(image.width(), image.height())
    }

    /// The key of the texture an image shader, a program's slot and a 3D scene read a colour from,
    /// which the sampler can tile: the texels of [`Self::drawn`] with none past the image's, which
    /// a wrapped read would take.
    pub(crate) fn standalone(image: &Image, mip_chain: bool) -> Self {
        Self {
            premultiplied: Self::drawn(image, mip_chain).premultiplied,
            ..Self::as_given(image, mip_chain)
        }
    }

    /// The key of [`Self::standalone`]'s texture with a chain for a cut-out whose texels are there
    /// from the alpha `cutoff` on, in steps of 1/255: its levels after the first hold how much of each
    /// texel is there. A `KTX2` image brings its levels, and keeps them.
    pub(crate) fn cutout(image: &Image, cutoff: NonZeroU8) -> Self {
        let is_decoded = matches!(image.content(), ImageContent::Pixels { .. });
        Self {
            cutoff: is_decoded.then_some(cutoff),
            ..Self::standalone(image, true)
        }
    }

    /// The key of [`Self::standalone`]'s texture with the texels as the image gives them, for a
    /// reader of other data than a colour: a slot of a program at `FilterQuality::None` and a 3D
    /// material's data maps.
    ///
    /// It is the key of [`Self::drawn`] too for an opaque `KTX2` image, which says so before its
    /// texels are read, and for an image wider than sRGB whose chain needs no texel past its own.
    pub(crate) fn as_given(image: &Image, mip_chain: bool) -> Self {
        Self {
            image: image.clone_handle(),
            mipmapped: match image.content() {
                // `mip_chain` is not read: a `KTX2` image builds no chain, so a
                // draw at any quality names this one key, and the refusal the
                // cache stores under it (`TextureCache::refused`) answers them all.
                ImageContent::Ktx2(ktx2) => ktx2.levels().len() > 1,
                _ => mip_chain,
            },
            premultiplied: false,
            own: Self::is_packed(image) || (mip_chain && Self::is_padded(image)),
            cutoff: None,
            tile: None,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct AtlasSlotRef {
    /// The generation of the page's texture: identifies the page even after an
    /// earlier emptied page is removed from `TextureCache::atlas_pages`.
    pub page_generation: PageGeneration,
    pub image_id: crate::resources::atlas::AtlasImageId,
}

/// Which program reads a texture's texels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum TexelRoute {
    /// The sampler interpolates them (`texture_sampled.wgsl`): premultiplied or opaque
    /// texels.
    Sampled,
    /// The shader weighs them one by one (`texture_walked.wgsl`): straight alpha.
    Walked,
}

/// The alpha the texels of a cached texture carry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TexelAlpha {
    /// Every texel is opaque.
    Opaque,
    /// The colours are multiplied by their alpha.
    Premultiplied,
    /// The colours are not multiplied by their alpha.
    Straight,
}

impl TexelAlpha {
    /// The alpha of an image's texels once they are uploaded, which multiplies them where
    /// `premultiplied`.
    const fn uploaded(is_opaque: bool, premultiplied: bool) -> Self {
        match (is_opaque, premultiplied) {
            (true, _) => Self::Opaque,
            (false, true) => Self::Premultiplied,
            (false, false) => Self::Straight,
        }
    }
}

#[derive(Debug)]
pub(crate) struct CachedTexture {
    pub view: TextureView,
    /// This placement of the image's texels (ADR-0461 §3): an image evicted
    /// and uploaded again, or repacked into another atlas slot, answers a new
    /// one, so a recording or a binding made against the old placement is
    /// never taken for it.
    pub generation: Generation,
    /// The draw that last uploaded or drew it.
    pub last_used: DrawTick,
    pub size_bytes: u64,
    /// Where the image lies in the texture, where that holds texels past it: an atlas page, or
    /// the whole cells of an image with a chain.
    pub uv_rect: Option<[f32; 4]>,
    pub atlas_slot: Option<AtlasSlotRef>,
    pub mip_count: u32,
    /// Whether a draw at `FilterQuality::Medium` or `High` reads the texture's levels: a
    /// generated mip chain, or a `KTX2` image's own. `Low` and `None` read level zero alone.
    pub has_levels: bool,
    /// The alpha every level's texels carry.
    pub alpha: TexelAlpha,
    /// Whether the alpha of the levels after the first is how much of a cut-out is there.
    pub holds_shares: bool,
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
        has_levels: bool,
        generation: Generation,
    ) -> Self {
        Self {
            view,
            generation,
            last_used: DrawTick::default(),
            size_bytes: size_bytes as u64,
            uv_rect: None,
            atlas_slot: None,
            mip_count,
            has_levels,
            alpha: TexelAlpha::Straight,
            holds_shares: false,
            tiles: None,
            range: None,
        }
    }

    /// This texture, whose texels carry `alpha`.
    #[must_use]
    const fn with_alpha(mut self, alpha: TexelAlpha) -> Self {
        self.alpha = alpha;
        self
    }

    /// How a draw reads this image: through the sampler where a weighted sum of the stored
    /// texels is the sum the image means, and texel by texel where each is first multiplied
    /// by its alpha.
    #[must_use]
    pub(crate) const fn route(&self) -> TexelRoute {
        match self.alpha {
            TexelAlpha::Opaque | TexelAlpha::Premultiplied => TexelRoute::Sampled,
            TexelAlpha::Straight => TexelRoute::Walked,
        }
    }

    /// The view of tile `tile`: the texture's own for an image of one texture.
    #[must_use]
    pub(crate) fn tile_view(&self, tile: u32) -> Option<&TextureView> {
        match &self.tiles {
            Some(grid) => grid.view(tile),
            None => (tile == 0).then_some(&self.view),
        }
    }

    fn new_atlas(
        atlas_view: TextureView,
        (width, height): (u32, u32),
        uv_rect: [f32; 4],
        slot: AtlasSlotRef,
        generation: Generation,
    ) -> Self {
        let size_bytes = u64::from(width) * u64::from(height) * 4;
        let mip_count = atlas_view.texture().mip_level_count();
        Self {
            view: atlas_view,
            generation,
            last_used: DrawTick::default(),
            size_bytes,
            uv_rect: Some(uv_rect),
            atlas_slot: Some(slot),
            mip_count,
            has_levels: mip_count > 1,
            alpha: TexelAlpha::Straight,
            holds_shares: false,
            tiles: None,
            range: None,
        }
    }

    #[must_use]
    pub(crate) const fn is_atlas_entry(&self) -> bool {
        self.atlas_slot.is_some()
    }

    /// The texels of level zero that hold an image of `size`, from its first one on: its own,
    /// and where it lies in whole cells the rest of them, which repeat its edges.
    #[must_use]
    pub(crate) fn texels_held(&self, size: [u32; 2]) -> [u32; 2] {
        match (self.is_atlas_entry(), self.uv_rect) {
            (true, _) if self.has_levels => size.map(whole_cells),
            (false, Some(_)) => [self.view.texture().width(), self.view.texture().height()],
            _ => size,
        }
    }

    /// The sides, in texels of level zero, of an image of `size`: its own, or, held as the levels
    /// of its chain that fit a texture, those of the first of them.
    #[must_use]
    pub(crate) fn image_sides(&self, size: [u32; 2]) -> [u32; 2] {
        if self.uv_rect.is_none() && self.tiles.is_none() {
            [self.view.texture().width(), self.view.texture().height()]
        } else {
            size
        }
    }

    /// The generation of the atlas page that holds the texture; `None` for a
    /// texture of its own.
    #[must_use]
    pub(crate) fn atlas_page_generation(&self) -> Option<PageGeneration> {
        self.atlas_slot.map(|s| s.page_generation)
    }

    fn record_use(&mut self, now: DrawTick) {
        self.last_used = now;
    }
}

/// Why the cache gave no texture for an image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum TextureLoadError {
    /// The image cannot become a texture on this device: an empty or
    /// oversized extent, or a buffer of the wrong length. Its caller reports it.
    Invalid(String),
    /// A `KTX2` image none of whose levels fits the device's texture side.
    Oversized {
        width: u32,
        height: u32,
        max_side: u32,
    },
    /// A `KTX2` image whose levels do not decode for this device, which has
    /// not their format. The cache warned when it stored the refusal and
    /// answers this, without decoding again, while frames draw the image.
    Refused(Ktx2DecodeError),
    /// The cache placed the last generation it can mint (ADR-0461 §3) and
    /// places no texture more.
    GenerationsSpent(IdExhausted),
    /// The memory ledger refused the upload past its hard limit (ADR-0461 §3).
    HardLimit {
        resource: &'static str,
        requested: usize,
        limit: usize,
    },
}

fn admit_ledger(
    ledger: Option<&mut crate::resources::memory::MemoryLedger>,
    resource: &'static str,
    bytes: u64,
) -> Result<(), TextureLoadError> {
    let Some(ledger) = ledger else {
        return Ok(());
    };
    ledger.admit(resource, bytes).map_err(|err| match err {
        crate::error::Error::PreparedResourceLimit {
            resource,
            requested,
            limit,
        } => TextureLoadError::HardLimit {
            resource,
            requested,
            limit,
        },
        other => TextureLoadError::Invalid(other.to_string()),
    })
}

impl From<IdExhausted> for TextureLoadError {
    fn from(spent: IdExhausted) -> Self {
        Self::GenerationsSpent(spent)
    }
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
                "no level of a {width}x{height} KTX2 image fits the {max_side}-texel texture side"
            ),
            Self::Refused(error) => write!(f, "KTX2 image refused: {error}"),
            Self::GenerationsSpent(spent) => {
                write!(f, "the texture cache placed its last generation: {spent}")
            }
            Self::HardLimit {
                resource,
                requested,
                limit,
            } => write!(
                f,
                "{resource} allocation ({requested} bytes) exceeds engine memory hard limit ({limit} bytes)"
            ),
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

/// A draw that samples an image at points of its own rather than over a quad. It draws nothing
/// where the cache holds no texels of the image, and its frame reports that at its end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WholeImageReader {
    /// An image shader, over a path, a rectangle or a textured mesh.
    ImageShader,
    /// A 3D material's colour or normal map.
    Material,
}

/// An image a [`WholeImageReader`] did not draw, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct UnsampledImage {
    pub reader: WholeImageReader,
    pub error: TextureLoadError,
}

/// The most [`UnsampledImage`]s a frame keeps for its report: one per image and
/// reader, the first eight. A frame that misses more reports the first eight.
const MAX_UNSAMPLED: usize = 8;

pub(crate) struct TextureCache {
    textures: FxHashMap<TextureKey, CachedTexture>,
    /// The refusals of the `KTX2` images whose levels did not decode for this
    /// device, the most recently drawn first. The cache serves every slot of
    /// its context, so no slot's frame end drops one: a refusal goes only by
    /// the cap or a `Critical` reclaim, and holds no device memory.
    refused: SmallLru<TextureKey, Ktx2DecodeError, MAX_REFUSALS>,
    ktx2_work: Ktx2Work,
    /// The images this frame's whole-image readers did not draw, reported once
    /// the frame is finished ([`Self::take_unsampled`]): a subscriber is user
    /// code, and one that panics mid-recording would unwind a half-built pass.
    unsampled: Vec<UnsampledImage>,
    /// The draws that read an image's levels for want of memory for its tiles, over the cache's life
    /// ([`Self::stand_ins`]).
    stand_ins: u64,
    cache_hits: usize,
    cache_misses: usize,
    device: Arc<Device>,
    queue: Arc<Queue>,
    /// What `device` can do, which says whether it samples a `KTX2` image's blocks.
    features: wgpu::Features,
    /// The draw the cache serves.
    now: DrawTick,
    /// The textures and pages evicted since the last report, which work
    /// already submitted may still sample.
    dropped: DroppedBytes,
    /// Running byte sum of standalone entries (`!is_atlas_entry()`).
    standalone_bytes: u64,
    /// Running byte sum of live `atlas_pages`.
    atlas_bytes: u64,
    /// GPU textures created by uploads and new atlas pages since the last read.
    texture_creations: u64,
    atlas_pages: Vec<TextureAtlas>,
    /// Whether an image found every page of its kind full: of one level, and of five.
    atlas_full: [bool; 2],
    /// The generations of the entries and atlas pages the cache places.
    generations: GenerationMint,
    /// Whether an entry or an atlas page went since
    /// [`Self::take_placements_gone`] last read it.
    placements_gone: bool,
    mip_generator: GpuMipmapGenerator,
    pending_mipmaps: Vec<PendingMipmaps>,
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
        let max_side = device.limits().max_texture_dimension_2d;
        let sdr_range = ImageRangeBinding::sdr(&device, &queue);
        Self {
            max_side,
            sdr_range,
            textures: FxHashMap::default(),
            refused: SmallLru::new(),
            ktx2_work: Ktx2Work::default(),
            unsampled: Vec::new(),
            stand_ins: 0,
            cache_hits: 0,
            cache_misses: 0,
            features: device.features(),
            device,
            queue,
            now: DrawTick::default(),
            dropped: DroppedBytes::default(),
            standalone_bytes: 0,
            atlas_bytes: 0,
            texture_creations: 0,
            atlas_pages: Vec::new(),
            atlas_full: [false; 2],
            generations: GenerationMint::default(),
            placements_gone: false,
            mip_generator,
            pending_mipmaps: Vec::new(),
            mip_chains_encoded: 0,
            #[cfg(test)]
            fault_next_decoded_upload: None,
        }
    }

    /// Notes that a draw reads the levels of an image whose tiles it asked for.
    pub(crate) fn note_stand_in(&mut self) {
        self.stand_ins += 1;
    }

    /// How many draws read levels in place of tiles so far. A recording that made one is not kept:
    /// the next one may find the memory.
    pub(crate) const fn stand_ins(&self) -> u64 {
        self.stand_ins
    }

    /// Notes that `reader` did not draw an image, refused with `error`, for the
    /// report made once the frame is finished. The first [`MAX_UNSAMPLED`]
    /// distinct notes of a frame are kept.
    pub(crate) fn note_unsampled(&mut self, reader: WholeImageReader, error: TextureLoadError) {
        let note = UnsampledImage { reader, error };
        if self.unsampled.len() < MAX_UNSAMPLED && !self.unsampled.contains(&note) {
            self.unsampled.push(note);
        }
    }

    /// The images whose whole-image readers drew nothing since the last call.
    pub(crate) fn take_unsampled(&mut self) -> Vec<UnsampledImage> {
        std::mem::take(&mut self.unsampled)
    }

    /// What averages the levels of the textures the cache holds.
    pub(crate) fn mipmaps(&self) -> &GpuMipmapGenerator {
        &self.mip_generator
    }

    /// Encodes any pending mipmap downsample blit passes onto the frame's active
    /// `FrameEncoder` before textures are sampled, preserving the single-submission contract.
    pub(crate) fn encode_pending_mipmaps(
        &mut self,
        encoder: &mut crate::device::encoder::FrameEncoder,
    ) {
        if self.pending_mipmaps.is_empty() {
            return;
        }
        encoder.with_debug_group("FLUI Mipmaps", |encoder| {
            for pending in self.pending_mipmaps.drain(..) {
                self.mip_generator.encode(&self.device, encoder, &pending);
                self.mip_chains_encoded = self.mip_chains_encoded.saturating_add(1);
            }
        });
    }

    /// GPU textures created by image uploads and new atlas pages since the last read.
    pub(crate) fn take_creations(&mut self) -> u64 {
        std::mem::take(&mut self.texture_creations)
    }

    /// Pipelines of the mip chains that were not ready when a frame asked, since the
    /// last take.
    pub(crate) fn take_pipeline_builds(&self) -> u32 {
        self.mip_generator.take_pipeline_builds()
    }

    /// Whether an entry or an atlas page went since the last call, which
    /// clears it: the bindings over what went are then to be dropped.
    pub(crate) fn take_placements_gone(&mut self) -> bool {
        std::mem::take(&mut self.placements_gone)
    }

    /// Whether the entry that holds `key`'s texture is still the placement
    /// `generation` names.
    pub(crate) fn is_placed(&self, key: &TextureKey, generation: Generation) -> bool {
        self.textures
            .get(key.entry(self.features, self.max_side).as_ref())
            .is_some_and(|cached| cached.generation == generation)
    }

    /// How many atlas pages of `levels` there are.
    fn pages_of(&self, levels: PageLevels) -> usize {
        self.atlas_pages
            .iter()
            .filter(|page| page.levels() == levels)
            .count()
    }

    /// Whether an atlas page of generation `page` is still one of the cache's.
    pub(crate) fn holds_page(&self, page: PageGeneration) -> bool {
        self.atlas_pages
            .iter()
            .any(|atlas| atlas.generation() == page)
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
    pub(crate) fn textures_contains_test(&self, id: &TextureKey) -> bool {
        self.textures
            .contains_key(id.entry(self.features, self.max_side).as_ref())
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

    /// Whether a draw of `image` whose pixels are `step` texels apart, in the direction they are
    /// closest in, reads its tiles: decoded pixels past the texture side, shown finer than the first
    /// level that fits it. A `KTX2` image is never tiled, and neither is one with a range: its map
    /// is sampled at the whole image's coordinates, which a tile's do not give (ADR-0457 §3).
    pub(crate) fn draws_tiles(&self, image: &Image, step: f64) -> bool {
        let level = first_level([image.width(), image.height()], self.max_side);
        level > 0
            && matches!(image.content(), ImageContent::Pixels { .. })
            && matches!(image.range(), ImageRange::Sdr)
            // Nearer to the level before it than to it.
            && step < f64::from(level).exp2() * std::f64::consts::FRAC_1_SQRT_2
    }

    /// Loads `image` as a grid of tiles with an apron each (ADR-0457 §3), one entry of the cache
    /// under the key of tile `0`, admitted under `ledger`'s hard limit before creating any
    /// tile texture. Tiles carry no mip chain.
    pub(crate) fn load_tiled_image_admitted<'a>(
        &'a mut self,
        image: &Image,
        ledger: &mut crate::resources::memory::MemoryLedger,
    ) -> Result<&'a CachedTexture, TextureLoadError> {
        self.load_tiled_image_inner(image, Some(ledger))
    }

    fn load_tiled_image_inner<'a>(
        &'a mut self,
        image: &Image,
        ledger: Option<&mut crate::resources::memory::MemoryLedger>,
    ) -> Result<&'a CachedTexture, TextureLoadError> {
        let key = TextureKey::drawn(image, false).with_tile(0);
        if self.textures.contains_key(&key) {
            self.cache_hits += 1;
            let entry = self
                .textures
                .get_mut(&key)
                .expect("BUG: TextureCache entry verified by contains_key must exist");
            entry.record_use(self.now);
            return Ok(entry);
        }
        let ImageContent::Pixels { bytes, .. } = image.content() else {
            return Err(TextureLoadError::Invalid(
                "only decoded pixels are drawn in tiles".to_string(),
            ));
        };
        let (planned_bytes, tile_count) =
            TileGrid::validate_and_measure(image, bytes, self.max_side)
                .map_err(TextureLoadError::Invalid)?;
        admit_ledger(ledger, "tiled image texture bytes", planned_bytes as u64)?;
        self.cache_misses += 1;
        let generation = self.generations.next()?;
        let alpha = alpha_uploaded(image.pixels(), bytes, key.premultiplied);
        let tiles::UploadedTiles { grid, size_bytes } = TileGrid::upload(
            &self.device,
            &self.queue,
            image,
            bytes,
            alpha,
            self.max_side,
        )
        .map_err(TextureLoadError::Invalid)?;
        self.texture_creations = self.texture_creations.saturating_add(tile_count);
        let first = grid
            .view(0)
            .cloned()
            .expect("BUG: a non-empty image has at least one tile");
        let mut cached = CachedTexture::new_standalone(first, size_bytes, 1, false, generation)
            .with_alpha(alpha);
        cached.tiles = Some(Box::new(grid));
        cached.record_use(self.now);
        self.standalone_bytes = self.standalone_bytes.saturating_add(cached.size_bytes);
        Ok(self.textures.entry(key).or_insert(cached))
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
    /// one with its chain: on an atlas page of levels, or, too large for a page, in a
    /// standalone texture whose chain [`Self::encode_pending_mipmaps`]
    /// generates once. The chained texture is keyed apart from the one-level
    /// entry ([`TextureKey::drawn`]), so an image drawn only without the
    /// chain never pays for it, and both can coexist within one frame and across
    /// `RecordingCache`.
    ///
    /// A `KTX2` image whose levels do not decode for this device is refused
    /// once: the refusal is stored under its key, warned and counted, and the
    /// draws that name the image, from any slot, answer
    /// [`TextureLoadError::Refused`] while it stays among the
    /// [`MAX_REFUSALS`] most recently drawn refusals.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn load_image_with_options(
        &mut self,
        image: &Image,
        mip_chain: bool,
    ) -> Result<&CachedTexture, TextureLoadError> {
        self.load_inner(TextureKey::drawn(image, mip_chain), None)
    }

    /// Loads the texture `key` names, admitted under `ledger`'s hard limit before creating
    /// any GPU texture.
    pub(crate) fn load_admitted<'a>(
        &'a mut self,
        key: TextureKey,
        ledger: &mut crate::resources::memory::MemoryLedger,
    ) -> Result<&'a CachedTexture, TextureLoadError> {
        self.load_inner(key, Some(ledger))
    }

    fn load_inner<'a>(
        &'a mut self,
        key: TextureKey,
        ledger: Option<&mut crate::resources::memory::MemoryLedger>,
    ) -> Result<&'a CachedTexture, TextureLoadError> {
        let entry = match key.entry(self.features, self.max_side) {
            Cow::Owned(entry) => Some(entry),
            Cow::Borrowed(_) => None,
        };
        let key = entry.unwrap_or(key);
        let wants_mipmaps = key.mipmapped;

        if self.textures.contains_key(&key) {
            self.cache_hits += 1;
            let entry = self
                .textures
                .get_mut(&key)
                .expect("BUG: TextureCache entry verified by contains_key must exist");
            entry.record_use(self.now);
            return Ok(entry);
        }
        let image = &key.image.clone_handle();

        match image.content() {
            // A `KTX2` image carries no range (`Image::try_with_range` refuses
            // one): its entry is charged its blocks alone.
            ImageContent::Ktx2(ktx2) => {
                if let Some(&mut error) = self.refused.get(&key.refusal()) {
                    return Err(TextureLoadError::Refused(error));
                }
                self.cache_misses += 1;
                match self.upload_ktx2_texture(ktx2, key.premultiplied, ledger) {
                    Ok(mut cached) => {
                        cached.record_use(self.now);
                        self.standalone_bytes =
                            self.standalone_bytes.saturating_add(cached.size_bytes);
                        Ok(self.textures.entry(key).or_insert(cached))
                    }
                    Err(TextureLoadError::Refused(error)) => {
                        self.ktx2_work.images_refused =
                            self.ktx2_work.images_refused.saturating_add(1);
                        self.refused.insert(key.refusal(), error);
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
            // An image wider than sRGB or past the texture side is never packed into the RGBA8
            // atlas, and neither is one with a range, whose map covers its own texture: its entry
            // is charged its pixels, its map and its range's parameters.
            ImageContent::Pixels { bytes, .. }
                if (wants_mipmaps && !key.premultiplied)
                    || key.own
                    || first_level(key.image_size(), self.max_side) > 0
                    || image.pixels() != ImagePixels::Rgba8
                    || !matches!(image.range(), ImageRange::Sdr) =>
            {
                self.cache_misses += 1;
                let mut cached = self.upload_standalone(&key, bytes, ledger)?;
                cached.record_use(self.now);
                let cached = self.with_range(cached, image, wants_mipmaps);
                self.standalone_bytes = self.standalone_bytes.saturating_add(cached.size_bytes);
                Ok(self.textures.entry(key).or_insert(cached))
            }
            ImageContent::Pixels { bytes, .. } => {
                self.load_from_rgba_admitted(key, image.width(), image.height(), bytes, ledger)
            }
            _ => Err(TextureLoadError::Invalid(
                "an image form this engine does not upload".to_string(),
            )),
        }
    }

    /// `cached` with the range of `image` uploaded beside it: the map is a
    /// second plane of the entry, under its key and charged to its size.
    fn with_range(
        &mut self,
        mut cached: CachedTexture,
        image: &Image,
        mip_chain: bool,
    ) -> CachedTexture {
        if let Some(uploaded) = ImageRangeBinding::upload(
            &self.device,
            &self.queue,
            image.range(),
            &self.sdr_range,
            mip_chain,
            self.max_side,
        ) {
            self.texture_creations = self
                .texture_creations
                .saturating_add(ImageRangeBinding::texture_count(image.range()));
            let map_bytes = u64::try_from(uploaded.size_bytes).unwrap_or(u64::MAX);
            cached.size_bytes = cached.size_bytes.saturating_add(map_bytes);
            cached.range = Some(uploaded.binding);
            if let Some(pending) = uploaded.pending_mipmap {
                self.pending_mipmaps.push(pending);
            }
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

    fn validate_rgba_extent(&self, width: u32, height: u32, data_len: usize) -> Result<(), String> {
        self.validate_extent(width, height, data_len, ImagePixels::Rgba8)
    }

    /// Whether a `width` by `height` texture of `pixels` has an extent that
    /// fits the device, and `data_len` holds exactly its pixels.
    fn validate_extent(
        &self,
        width: u32,
        height: u32,
        data_len: usize,
        pixels: ImagePixels,
    ) -> Result<(), String> {
        validate_texels([width, height], data_len, pixels)?;
        let max_dim = self.max_side;
        if width > max_dim || height > max_dim {
            return Err(format!(
                "RGBA texture dimensions {width}x{height} exceed the texture side ({max_dim})"
            ));
        }
        Ok(())
    }

    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn load_from_rgba(
        &mut self,
        id: TextureKey,
        width: u32,
        height: u32,
        data: &[u8],
    ) -> Result<&CachedTexture, String> {
        self.load_from_rgba_admitted(id, width, height, data, None)
            .map_err(|err| err.to_string())
    }

    fn load_from_rgba_admitted<'a>(
        &'a mut self,
        id: TextureKey,
        width: u32,
        height: u32,
        data: &[u8],
        mut ledger: Option<&mut crate::resources::memory::MemoryLedger>,
    ) -> Result<&'a CachedTexture, TextureLoadError> {
        use std::collections::hash_map::Entry;

        self.validate_rgba_extent(width, height, data.len())
            .map_err(TextureLoadError::Invalid)?;

        if self.textures.contains_key(&id) {
            self.cache_hits += 1;
            let entry = self
                .textures
                .get_mut(&id)
                .expect("BUG: TextureCache entry verified by contains_key must exist");
            entry.record_use(self.now);
            return Ok(entry);
        }

        self.cache_misses += 1;

        if fits_in_atlas(width, height) {
            let mut packed: Option<(
                usize,
                crate::resources::atlas::AtlasImageId,
                crate::resources::atlas::AtlasRect,
            )> = None;
            let levels = PageLevels::of(id.mipmapped);
            for (page_idx, page) in self.atlas_pages.iter_mut().enumerate() {
                if page.levels() == levels
                    && let Some((image_id, rect)) = page.allocate(width, height)
                {
                    packed = Some((page_idx, image_id, rect));
                    break;
                }
            }
            let pages = self.pages_of(levels);
            if packed.is_none() && pages < MAX_ATLAS_PAGES {
                let side = match levels {
                    PageLevels::Five if pages == 0 => ATLAS_FIRST_LEVELS_SIZE,
                    _ => ATLAS_DEFAULT_SIZE,
                };
                if admit_ledger(
                    ledger.as_deref_mut(),
                    "image texture atlas page",
                    levels.page_bytes(side, side),
                )
                .is_ok()
                {
                    let next_page = self.generations.next_page()?;
                    let page_idx = self.atlas_pages.len();
                    self.texture_creations = self.texture_creations.saturating_add(1);
                    let mut new_page = TextureAtlas::new(
                        &self.device,
                        side,
                        side,
                        IMAGE_TEXTURE_FORMAT,
                        levels,
                        next_page,
                    );
                    self.atlas_bytes = self.atlas_bytes.saturating_add(new_page.bytes());
                    if let Some((image_id, rect)) = new_page.allocate(width, height) {
                        packed = Some((page_idx, image_id, rect));
                    }
                    self.atlas_pages.push(new_page);
                }
            }

            if let Some((page_idx, image_id, rect)) = packed {
                let generation = match self.generations.next() {
                    Ok(generation) => generation,
                    Err(spent) => {
                        self.atlas_pages[page_idx].deallocate(image_id);
                        if self.atlas_pages[page_idx].is_empty() {
                            let removed_page = self.atlas_pages.remove(page_idx);
                            let freed = removed_page.bytes();
                            self.atlas_bytes = self.atlas_bytes.saturating_sub(freed);
                            self.dropped.add(MemoryClass::Cache, freed);
                        }
                        return Err(spent.into());
                    }
                };
                let atlas = &self.atlas_pages[page_idx];
                let alpha = alpha_uploaded(ImagePixels::Rgba8, data, id.premultiplied);
                let mut texels = Cow::Borrowed(data);
                if alpha == TexelAlpha::Premultiplied {
                    premultiply_rgba8(texels.to_mut());
                }
                atlas.upload_image(&self.queue, image_id, &texels);
                let (atlas_w, atlas_h) = atlas.dimensions();
                let (min_uv, max_uv) = rect.uv_coords(atlas_w, atlas_h);
                let uv_rect = [min_uv[0], min_uv[1], max_uv[0], max_uv[1]];
                let atlas_view = atlas.shared_view();
                let page_generation = atlas.generation();
                let mut cached_texture = CachedTexture::new_atlas(
                    atlas_view,
                    (width, height),
                    uv_rect,
                    AtlasSlotRef {
                        page_generation,
                        image_id,
                    },
                    generation,
                )
                .with_alpha(alpha);
                cached_texture.record_use(self.now);
                return match self.textures.entry(id) {
                    Entry::Vacant(entry) => Ok(entry.insert(cached_texture)),
                    Entry::Occupied(_) => {
                        unreachable!("BUG: checked contains_key before atlas insertion")
                    }
                };
            }

            if self.pages_of(levels) >= MAX_ATLAS_PAGES {
                self.atlas_full[levels as usize] = true;
            }
        }

        let mut cached = self.upload_standalone(&id, data, ledger)?;
        cached.record_use(self.now);
        self.standalone_bytes = self.standalone_bytes.saturating_add(cached.size_bytes);
        Ok(self.textures.entry(id).or_insert(cached))
    }

    /// Uploads `image`'s pixels `data` as a texture of its own, outside the atlas:
    /// in the texture format of its pixels, premultiplied where `key` asks, reduced to the first
    /// level of its chain that fits the texture side, with the
    /// generated mip chain of a mipmapped `key`.
    fn upload_standalone(
        &mut self,
        key: &TextureKey,
        data: &[u8],
        ledger: Option<&mut crate::resources::memory::MemoryLedger>,
    ) -> Result<CachedTexture, TextureLoadError> {
        let TextureKey {
            image,
            mipmapped: mip_chain,
            premultiplied,
            own,
            cutoff,
            tile: _,
        } = key;
        let (mip_chain, premultiplied, cutoff) = (*mip_chain, *premultiplied, *cutoff);
        let size = key.image_size();
        let level = first_level(size, self.max_side);
        let [width, height] = level_sides(size, level);
        let pixels = image.pixels();
        let (format, texel_storage) = match pixels {
            ImagePixels::Rgba8 => (IMAGE_TEXTURE_FORMAT, TexelStorage::Rgba8),
            ImagePixels::Rgba16Float => (WIDE_IMAGE_TEXTURE_FORMAT, TexelStorage::Rgba16Float),
            other => {
                return Err(TextureLoadError::Invalid(format!(
                    "no texture format uploads {other:?} pixels"
                )));
            }
        };
        validate_texels(size, data.len(), pixels).map_err(TextureLoadError::Invalid)?;
        // Whole cells, where the device's side has room for them. The first level of an image past
        // the side is made of parts of texels where a side is odd, and no cell mends that.
        let in_cells = mip_chain && !own && level == 0 && TextureKey::is_padded(image);
        let [held_width, held_height] = if in_cells {
            [width, height].map(|side| match whole_cells(side) {
                cells if cells <= self.max_side => cells,
                _ => side,
            })
        } else {
            [width, height]
        };
        let is_padded = [held_width, held_height] != [width, height];
        let level_zero = held_width as usize * held_height as usize * pixels.bytes_per_pixel();
        let mip_count = if mip_chain {
            // By the image's own sides: whole cells would add a level, and a pass, to 1023 texels.
            width.max(height).ilog2() + 1
        } else {
            1
        };
        let size_bytes = if mip_count > 1 {
            level_zero.saturating_add(level_zero / 3)
        } else {
            level_zero
        };
        let range_bytes = ImageRangeBinding::byte_size(image.range(), mip_chain, self.max_side);
        let total_admit = size_bytes.saturating_add(range_bytes);
        admit_ledger(ledger, "standalone image texture bytes", total_admit as u64)?;
        let generation = self.generations.next()?;
        let mut usage = TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST;
        if mip_count > 1 {
            usage |= TextureUsages::RENDER_ATTACHMENT;
        }
        self.texture_creations = self.texture_creations.saturating_add(1);
        let texture = self.device.create_texture(&TextureDescriptor {
            label: Some("Cached Standalone Texture"),
            size: Extent3d {
                width: held_width,
                height: held_height,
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

        let alpha = alpha_uploaded(pixels, data, premultiplied);
        let row_bytes = width as usize * pixels.bytes_per_pixel();
        if level > 0 {
            let mean = match alpha {
                TexelAlpha::Opaque => Mean::Plain,
                TexelAlpha::Premultiplied => Mean::Premultiplied,
                TexelAlpha::Straight => Mean::Straight,
            };
            Reduction::new(data, (texel_storage, mean), size, [width, height])
                .write(&self.queue, &texture);
        } else if alpha == TexelAlpha::Premultiplied {
            let repeats = [0, (held_width - width) as usize];
            write_in_bands(
                &self.queue,
                &texture,
                pixels.bytes_per_pixel(),
                |row, band| {
                    let start = band.len();
                    let at = row.min(height - 1) as usize * row_bytes;
                    let own = &data[at..at + row_bytes];
                    append_row(band, own, pixels.bytes_per_pixel(), repeats);
                    premultiply_rgba8(&mut band[start..]);
                },
            );
        } else {
            write_with_repeats(
                &self.queue,
                &texture,
                pixels.bytes_per_pixel(),
                data,
                [width, height],
            );
        }

        if mip_count > 1 {
            self.pending_mipmaps.push(PendingMipmaps {
                texture: texture.clone(),
                image: [width, height],
                levels: mip_count,
                straight: alpha == TexelAlpha::Straight,
                cutoff,
            });
        }

        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let mut cached =
            CachedTexture::new_standalone(view, size_bytes, mip_count, mip_count > 1, generation)
                .with_alpha(alpha);
        cached.holds_shares = cutoff.is_some() && mip_count > 1;
        cached.uv_rect = is_padded.then_some([
            0.0,
            0.0,
            width as f32 / held_width as f32,
            height as f32 / held_height as f32,
        ]);
        Ok(cached)
    }

    /// Uploads `ktx2`'s blocks where the device has their format, and
    /// otherwise each level decoded to `RGBA8`, one at a time, each dropped
    /// once it is written. Levels past the texture side are left out before
    /// anything is decoded.
    fn upload_ktx2_texture(
        &mut self,
        ktx2: &Ktx2Image,
        premultiplied: bool,
        ledger: Option<&mut crate::resources::memory::MemoryLedger>,
    ) -> Result<CachedTexture, TextureLoadError> {
        if ktx2.width() == 0 || ktx2.height() == 0 || ktx2.levels().is_empty() {
            return Err(TextureLoadError::Invalid(
                "invalid empty KTX2 dimensions or mip chain".to_string(),
            ));
        }
        // A `KTX2` image past the texture side is held as the levels it brings that fit.
        let Some(skipped) = first_ktx2_level(ktx2, self.max_side) else {
            return Err(TextureLoadError::Oversized {
                width: ktx2.width(),
                height: ktx2.height(),
                max_side: self.max_side,
            });
        };
        let levels = &ktx2.levels()[skipped..];
        let sides = Extent3d {
            width: levels[0].width(),
            height: levels[0].height(),
            depth_or_array_layers: 1,
        };

        let (bw, bh) = ktx2.format().block_dimensions();
        if let Some(gpu_format) = sampled_format(ktx2, self.features, self.max_side) {
            let planned_bytes: usize = levels.iter().map(|level| level.bytes().len()).sum();
            admit_ledger(ledger, "KTX2 image texture bytes", planned_bytes as u64)?;
            let generation = self.generations.next()?;
            // Upload every mip level at its physical block-aligned extent:
            // WebGPU requires `write_texture` sizes on compressed textures to
            // be multiples of `(bw, bh)`.
            let mip_count = levels.len() as u32;
            self.texture_creations = self.texture_creations.saturating_add(1);
            let texture = self.device.create_texture(&TextureDescriptor {
                label: Some("Cached KTX2 Compressed Texture"),
                size: sides,
                mip_level_count: mip_count,
                sample_count: 1,
                dimension: TextureDimension::D2,
                format: gpu_format,
                usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
                view_formats: &[],
                texture_binding_view_dimension: None,
            });

            let block_bytes = ktx2.format().block_bytes();
            let alpha = TexelAlpha::uploaded(ktx2.is_opaque(), premultiplied && (bw, bh) == (1, 1));
            let mut total_bytes = 0usize;
            for (mip_idx, level) in levels.iter().enumerate() {
                let phys_w = level.width().div_ceil(bw) * bw;
                let phys_h = level.height().div_ceil(bh) * bh;
                let blocks_x = phys_w / bw;
                let blocks_y = phys_h / bh;
                let mut texels = Cow::Borrowed(level.bytes());
                if alpha == TexelAlpha::Premultiplied {
                    premultiply_rgba8(texels.to_mut());
                }
                self.queue.write_texture(
                    TexelCopyTextureInfo {
                        texture: &texture,
                        mip_level: mip_idx as u32,
                        origin: Origin3d::ZERO,
                        aspect: wgpu::TextureAspect::All,
                    },
                    &texels,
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
                generation,
            )
            .with_alpha(alpha));
        }

        // Software fallback for adapters lacking hardware block compression.
        // Level zero decodes before the texture is created, so a format this
        // build has no decoder for is refused without a GPU object; each
        // level's pixels live only until `write_texture` has copied them.
        let first = self.decode_ktx2_level(ktx2, skipped)?;
        let planned_bytes: usize = levels.iter().fold(0usize, |acc, level| {
            acc.saturating_add(
                (level.width() as usize)
                    .saturating_mul(level.height() as usize)
                    .saturating_mul(4),
            )
        });
        admit_ledger(
            ledger,
            "decoded KTX2 image texture bytes",
            planned_bytes as u64,
        )?;
        let generation = self.generations.next()?;
        let mip_count = levels.len() as u32;
        self.texture_creations = self.texture_creations.saturating_add(1);
        let texture = self.device.create_texture(&TextureDescriptor {
            label: Some("Cached KTX2 Decoded Fallback Texture"),
            size: sides,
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
        let alpha = TexelAlpha::uploaded(ktx2.is_opaque(), premultiplied);
        for (mip_idx, level) in levels.iter().enumerate() {
            let mut rgba = match first.take() {
                Some(rgba) => rgba,
                None => self.decode_ktx2_level(ktx2, skipped + mip_idx)?,
            };
            if alpha == TexelAlpha::Premultiplied {
                premultiply_rgba8(&mut rgba);
            }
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
        Ok(
            CachedTexture::new_standalone(view, total_bytes, mip_count, mip_count > 1, generation)
                .with_alpha(alpha),
        )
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

    /// The entry that holds `id`'s texture at whatever placement, marked used
    /// by the current draw, for a test that reads it.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn get(&mut self, id: &TextureKey) -> Option<&CachedTexture> {
        let cached = self
            .textures
            .get_mut(id.entry(self.features, self.max_side).as_ref())?;
        cached.record_use(self.now);
        Some(cached)
    }

    /// The entry that holds `id`'s texture while it is still the placement
    /// `generation` names, marked used by the current draw: for a tile, its
    /// image's entry, whose [`CachedTexture::tile_view`] gives the tile. A
    /// draw recorded against another placement gets nothing, so it never
    /// samples texels its UV rectangle does not name.
    pub(crate) fn get_at(
        &mut self,
        id: &TextureKey,
        generation: Generation,
    ) -> Option<&CachedTexture> {
        let cached = self
            .textures
            .get_mut(id.entry(self.features, self.max_side).as_ref())
            .filter(|cached| cached.generation == generation)?;
        cached.record_use(self.now);
        self.cache_hits += 1;
        Some(cached)
    }

    /// Marks used by the current draw the entry of every image a kept
    /// recording draws, as drawing them does, so no eviction before the
    /// frame's replay takes one. `false` when one of them is gone or placed
    /// again since: the recording names texels the entry no longer holds and
    /// is recorded again (ADR-0461 §3).
    pub(crate) fn retain<'a>(
        &mut self,
        placements: impl IntoIterator<Item = (&'a TextureKey, Generation)>,
    ) -> bool {
        let now = self.now;
        placements.into_iter().all(|(key, generation)| {
            let Some(cached) = self
                .textures
                .get_mut(key.entry(self.features, self.max_side).as_ref())
                .filter(|cached| cached.generation == generation)
            else {
                return false;
            };
            cached.record_use(now);
            true
        })
    }

    /// The bytes the cache holds: its standalone textures and its atlas pages.
    pub(crate) fn memory_bytes(&self) -> u64 {
        self.standalone_bytes.saturating_add(self.atlas_bytes)
    }

    fn deallocate_atlas_slot(&mut self, slot: AtlasSlotRef) -> u64 {
        let Some(page_idx) = self
            .atlas_pages
            .iter()
            .position(|page| page.generation() == slot.page_generation)
        else {
            return 0;
        };
        self.atlas_pages[page_idx].deallocate(slot.image_id);
        let levels = self.atlas_pages[page_idx].levels();
        self.atlas_full[levels as usize] = false;
        if self.atlas_pages[page_idx].is_empty() {
            let removed_page = self.atlas_pages.remove(page_idx);
            if self.atlas_pages.is_empty() {
                self.atlas_pages.shrink_to_fit();
            }
            let freed = removed_page.bytes();
            self.atlas_bytes = self.atlas_bytes.saturating_sub(freed);
            return freed;
        }
        0
    }

    /// Evicts the textures last used before `before`, oldest first, until
    /// `need` bytes are gone, returning freed atlas slots individually to
    /// `etagere::AtlasAllocator`; each atlas page goes as soon as its own last
    /// entry is evicted.
    fn evict(&mut self, before: DrawTick, need: u64) -> EvictionResult {
        let mut stale: Vec<(DrawTick, TextureKey)> = self
            .textures
            .iter()
            .filter(|(_, t)| t.last_used < before)
            .map(|(id, t)| (t.last_used, id.clone()))
            .collect();
        stale.sort_short_by_key(|(tick, _)| *tick);

        let held = self.memory_bytes();
        let mut removed_any = false;
        for (_, id) in stale {
            if held.saturating_sub(self.memory_bytes()) >= need {
                break;
            }
            let Some(removed) = self.textures.remove(&id) else {
                continue;
            };
            removed_any = true;
            if let Some(slot) = removed.atlas_slot {
                let _ = self.deallocate_atlas_slot(slot);
            } else {
                self.standalone_bytes = self.standalone_bytes.saturating_sub(removed.size_bytes);
            }
        }
        if self.textures.is_empty() {
            self.textures.shrink_to_fit();
            self.pending_mipmaps.clear();
            self.pending_mipmaps.shrink_to_fit();
        }
        self.placements_gone |= removed_any;
        let bytes = held.saturating_sub(self.memory_bytes());
        self.dropped.add(MemoryClass::Cache, bytes);
        EvictionResult { bytes }
    }

    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn evict_entry(&mut self, id: &TextureKey) -> bool {
        let Some(removed) = self
            .textures
            .remove(id.entry(self.features, self.max_side).as_ref())
        else {
            return false;
        };
        let freed = if let Some(slot) = removed.atlas_slot {
            self.deallocate_atlas_slot(slot)
        } else {
            self.standalone_bytes = self.standalone_bytes.saturating_sub(removed.size_bytes);
            removed.size_bytes
        };
        self.dropped.add(MemoryClass::Cache, freed);
        self.placements_gone = true;
        true
    }

    /// Forgets the images refused so far, under `Critical` pressure: each
    /// refusal's key holds its image's blocks. A refused image drawn again is
    /// tried and refused once more.
    pub(crate) fn release_refusals(&mut self) {
        self.refused.clear();
    }

    #[cfg(test)]
    pub(crate) fn mark_atlas_full(&mut self) {
        self.atlas_full = [true; 2];
    }

    /// Frees the atlas slots of the entries the current draw did not use, on the
    /// pages of the kind ([`PageLevels`]) an image found all full; answers whether
    /// it freed any. An image it freed is placed again under a new generation when
    /// it is next drawn, and any page left empty goes at once.
    pub(crate) fn repack_atlas(&mut self) -> bool {
        let full = self.atlas_full;
        if full == [false; 2] {
            return false;
        }
        let now = self.now;
        let kind = |t: &CachedTexture| PageLevels::of(t.has_levels) as usize;
        let is_stale = |t: &CachedTexture| t.is_atlas_entry() && full[kind(t)] && t.last_used < now;
        // A kind whose images are all of this draw stays full.
        let mut freed = [false; 2];
        for stale in self.textures.values().filter(|t| is_stale(t)) {
            freed[kind(stale)] = true;
        }
        if freed == [false; 2] {
            return false;
        }
        let pages = &mut self.atlas_pages;
        self.textures.retain(|_, t| {
            if let Some(slot) = t.atlas_slot
                && is_stale(t)
            {
                if let Some(page) = pages
                    .iter_mut()
                    .find(|p| p.generation() == slot.page_generation)
                {
                    page.deallocate(slot.image_id);
                }
                return false;
            }
            true
        });
        let mut freed_pages = 0_u64;
        self.atlas_pages.retain(|page| {
            if page.is_empty() {
                freed_pages = freed_pages.saturating_add(page.bytes());
                false
            } else {
                true
            }
        });
        if self.atlas_pages.is_empty() {
            self.atlas_pages.shrink_to_fit();
        }
        self.atlas_bytes = self.atlas_bytes.saturating_sub(freed_pages);
        self.dropped.add(MemoryClass::Cache, freed_pages);
        for (full, freed) in self.atlas_full.iter_mut().zip(freed) {
            *full &= !freed;
        }
        self.placements_gone = true;
        true
    }

    #[must_use]
    pub(crate) fn atlas_occupancy_permille(&self) -> u16 {
        self.atlas_pages
            .iter()
            .map(TextureAtlas::occupancy_permille)
            .max()
            .unwrap_or(0)
    }
}

impl MemoryHolder for TextureCache {
    fn report(&mut self, report: &mut HolderReport<'_>) {
        let bytes = self.memory_bytes();
        report.held(MemoryHolderKind::Images, MemoryClass::Cache, bytes);
        report.dropped(MemoryHolderKind::Images, &mut self.dropped);
    }

    fn begin_draw(&mut self, now: DrawTick) {
        self.now = now;
    }

    fn oldest(&self, class: MemoryClass, now: DrawTick) -> Option<DrawTick> {
        if class != MemoryClass::Cache {
            return None;
        }
        // Standalone textures free bytes immediately at their own `last_used`.
        // An atlas page frees bytes only when its newest occupant is evicted,
        // so its release age is `max(last_used)` across entries on that page
        // (matching `GlyphAtlas::oldest`). Reporting an older partial entry
        // would free 0 bytes and stall `evict_in_order`.
        let mut oldest_standalone: Option<DrawTick> = None;
        let mut page_release_ages: smallvec::SmallVec<[(_, DrawTick); 8]> =
            smallvec::SmallVec::new();
        for entry in self.textures.values() {
            if let Some(slot) = entry.atlas_slot {
                let page_gen = slot.page_generation;
                if let Some((_, max_tick)) =
                    page_release_ages.iter_mut().find(|(g, _)| *g == page_gen)
                {
                    if entry.last_used > *max_tick {
                        *max_tick = entry.last_used;
                    }
                } else {
                    page_release_ages.push((page_gen, entry.last_used));
                }
            } else if entry.last_used < now {
                oldest_standalone =
                    Some(oldest_standalone.map_or(entry.last_used, |cur| cur.min(entry.last_used)));
            }
        }
        let oldest_page = page_release_ages
            .into_iter()
            .map(|(_, release_age)| release_age)
            .filter(|tick| *tick < now)
            .min();
        match (oldest_standalone, oldest_page) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    fn evict_oldest(&mut self, class: MemoryClass, before: DrawTick, need: u64) -> EvictionResult {
        if class != MemoryClass::Cache {
            return EvictionResult::default();
        }
        self.evict(before, need)
    }
}

/// Whether an image of these sides has texels, and `data_len` holds exactly them as `pixels`.
fn validate_texels(
    [width, height]: [u32; 2],
    data_len: usize,
    pixels: ImagePixels,
) -> Result<(), String> {
    if width == 0 || height == 0 {
        return Err(format!(
            "invalid zero RGBA texture dimensions {width}x{height}"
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
    Ok(())
}

/// The first level `ktx2` brings that fits textures of `max_side`, or `None` where none does.
fn first_ktx2_level(ktx2: &Ktx2Image, max_side: u32) -> Option<usize> {
    ktx2.levels()
        .iter()
        .position(|level| level.width() <= max_side && level.height() <= max_side)
}

/// The texture format in which a device with `features` and textures of `max_side` samples
/// `ktx2`'s levels as they are, or `None` where they decode to `RGBA8` on the CPU: by their format
/// ([`ktx2_native_format`]) and by the extent of the first of them that fits, since WebGPU asks
/// for whole blocks at level zero.
fn sampled_format(
    ktx2: &Ktx2Image,
    features: wgpu::Features,
    max_side: u32,
) -> Option<TextureFormat> {
    let (width, height) = ktx2.format().block_dimensions();
    let first = &ktx2.levels()[first_ktx2_level(ktx2, max_side)?];
    if first.width().is_multiple_of(width) && first.height().is_multiple_of(height) {
        ktx2_native_format(ktx2, features)
    } else {
        None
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A premultiplied channel is the nearest code to `channel * alpha / 255`, for every channel
    /// under every alpha, and the alpha stays.
    ///
    /// Red-check: leave out the rounding constant, and a code differs.
    /// ```diff
    /// src/resources/texture_cache/rows.rs
    /// -            let product = pair * alpha + 0x0080_0080;
    /// +            let product = pair * alpha;
    /// ```
    /// Red-check: let one channel's product carry into the next, and a code differs.
    /// ```diff
    /// src/resources/texture_cache/rows.rs
    /// -            ((product + ((product >> 8) & PAIR)) >> 8) & PAIR
    /// +            ((product + (product >> 8)) >> 8) & PAIR
    /// ```
    #[test]
    fn a_premultiplied_channel_is_the_nearest_code() {
        for alpha in 0..=255_u8 {
            let mut texels: Vec<u8> = (0..=255_u8)
                .flat_map(|channel| [channel, 255 - channel, channel ^ 0x55, alpha])
                .collect();
            let straight = texels.clone();
            premultiply_rgba8(&mut texels);
            for (given, texel) in straight.as_chunks::<4>().0.iter().zip(texels.as_chunks().0) {
                let expected = [0, 1, 2].map(|at| {
                    let product = f64::from(given[at]) * f64::from(alpha);
                    (product / 255.0).round() as u8
                });
                let [red, green, blue, kept] = *texel;
                assert_eq!(([red, green, blue], kept), (expected, alpha), "{given:?}");
            }
        }
    }

    #[cfg(feature = "testing")]
    #[test]
    fn partial_atlas_eviction_does_not_stall_eviction_of_newer_atlas_or_standalone_entries() {
        use crate::resources::memory::{MemoryHolder as _, MemoryLedger, evict_to};

        let (device, queue) =
            crate::tests::support::noop_device_and_queue_with(wgpu::Features::empty());
        let mipmaps = crate::resources::mipmap::GpuMipmapGenerator::new(
            &device,
            crate::device::pipeline_device::PipelineSource::default(),
        );
        let mut cache = TextureCache::new(device, queue, mipmaps);
        let mut ledger = MemoryLedger::default();

        // Case 1: two atlas entries on one page (tick 1, tick 2) + standalone image (tick 2).
        // Evicting to 0 at tick 3 must reclaim both the atlas page and the standalone image.
        let icon_a = Image::from_rgba8(32, 32, vec![10; 32 * 32 * 4]);
        let icon_b = Image::from_rgba8(32, 32, vec![20; 32 * 32 * 4]);
        let standalone = Image::from_rgba8(512, 512, vec![30; 512 * 512 * 4]);

        ledger.advance_tick();
        cache.begin_draw(ledger.tick());
        let cached_a = cache
            .load_admitted(TextureKey::drawn(&icon_a, false), &mut ledger)
            .expect("icon_a uploads into atlas");
        assert!(cached_a.atlas_slot.is_some());

        ledger.advance_tick();
        cache.begin_draw(ledger.tick());
        let cached_b = cache
            .load_admitted(TextureKey::drawn(&icon_b, false), &mut ledger)
            .expect("icon_b uploads into same atlas page");
        assert!(cached_b.atlas_slot.is_some());
        let cached_s = cache
            .load_admitted(TextureKey::drawn(&standalone, false), &mut ledger)
            .expect("standalone uploads");
        assert!(cached_s.atlas_slot.is_none());

        ledger.advance_tick();
        cache.begin_draw(ledger.tick());
        let _ = evict_to(&mut ledger, &mut [&mut cache], 0);
        assert_eq!(
            cache.memory_bytes(),
            0,
            "evict_to(0) must not stall on partial atlas eviction"
        );

        // Case 2: an atlas page pinned by a live icon at `now` plus an older icon from an
        // earlier tick must NOT stall eviction of a stale standalone image.
        let old_icon = Image::from_rgba8(32, 32, vec![40; 32 * 32 * 4]);
        let live_icon = Image::from_rgba8(32, 32, vec![50; 32 * 32 * 4]);
        let stale_photo = Image::from_rgba8(512, 512, vec![60; 512 * 512 * 4]);

        ledger.advance_tick();
        cache.begin_draw(ledger.tick());
        let _ = cache
            .load_admitted(TextureKey::drawn(&old_icon, false), &mut ledger)
            .expect("old_icon uploads");

        ledger.advance_tick();
        cache.begin_draw(ledger.tick());
        let _ = cache
            .load_admitted(TextureKey::drawn(&stale_photo, false), &mut ledger)
            .expect("stale_photo uploads");
        let standalone_bytes = cache.standalone_bytes;
        assert!(standalone_bytes > 0);

        ledger.advance_tick();
        cache.begin_draw(ledger.tick());
        let _ = cache
            .load_admitted(TextureKey::drawn(&live_icon, false), &mut ledger)
            .expect("live_icon pins atlas page at now");

        let _ = evict_to(&mut ledger, &mut [&mut cache], 0);
        assert_eq!(
            cache.standalone_bytes, 0,
            "stale standalone texture must still be evicted when an atlas page is pinned"
        );
    }
}
