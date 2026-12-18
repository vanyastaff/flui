//! [`ImageCache`]: the decoded images one cache keeps, and the loads that
//! fill it.

use std::num::NonZeroUsize;
use std::sync::Arc;

use flui_foundation::memory::{MemoryPressureLevel, ReclaimMemory};
use flui_painting::paint::{DecodedImage, ImageRequest};

mod encoded;
mod loads;
mod ordered_slots;
mod priority;

pub use encoded::EncodedImage;
pub use loads::{ImageLoad, ImageSource, LoadServices};
pub use priority::{LoadPriority, SharedPriority};

/// How an [`ImageCache`] keeps and decodes images.
///
/// ```
/// use std::num::NonZeroUsize;
/// use flui_assets::{ImageCache, ImageCacheConfig};
///
/// let cache = ImageCache::new(
///     ImageCacheConfig::default()
///         .budget(64 * 1024 * 1024)
///         .decode_threads(NonZeroUsize::MIN),
/// );
/// # drop(cache);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImageCacheConfig {
    budget: usize,
    decode_threads: NonZeroUsize,
}

impl Default for ImageCacheConfig {
    fn default() -> Self {
        Self {
            budget: loads::DEFAULT_DECODED_IMAGE_BYTES,
            decode_threads: loads::default_decode_threads(),
        }
    }
}

impl ImageCacheConfig {
    /// Keep at most `bytes` of decoded pixels (the image's
    /// [`held_bytes`](flui_painting::paint::Image::held_bytes): `width * height * 4`
    /// per RGBA8 image, `* 8` per `Rgba16Float` one, and a gain map's samples beside
    /// its base), of the encoded bytes an entry
    /// keeps to decode a larger size from, and of the encoded bytes a source in
    /// memory keeps alive while its image is kept.
    ///
    /// The least recently used images go first once the total passes it.
    /// The kept encoded bytes go before the pixels: an image is kept with its
    /// bytes only when they fit beside every image already kept, otherwise
    /// without them, so they never evict another image, and memory pressure
    /// takes them from every image before it evicts one. An image larger than
    /// the budget is handed to its waiters and not kept, and `0` keeps none.
    /// Loads in flight are still shared. The default is 256 MiB,
    /// and 64 MiB on Android, iOS and the web, where the system ends a process
    /// for its footprint long before it runs out of address space.
    #[must_use]
    pub const fn budget(mut self, bytes: usize) -> Self {
        self.budget = bytes;
        self
    }

    /// Run at most `threads` decodes at once.
    ///
    /// Decodes run on the compute lane of the lanes each load is given, never
    /// on its IO lane. The default is half the available cores, at most four,
    /// so decoding never takes the cores the owner and raster threads need.
    #[must_use]
    pub const fn decode_threads(mut self, threads: NonZeroUsize) -> Self {
        self.decode_threads = threads;
        self
    }
}

/// The decoded images an application shows, and the loads that fill them.
///
/// One entry per source, at the largest size its requests asked for, is
/// served from a byte-budgeted LRU ([`ImageCacheConfig::budget`]) to a
/// request it covers; a request for a source already loading joins that
/// load; a cold request reads its source on the IO lane of the caller's
/// lanes and decodes it on their compute lane. The cache starts no
/// runtime or thread of its own. Two sources are the same image only within
/// one cache: each cache keeps its own decoded images.
pub struct ImageCache {
    images: Arc<loads::DecodedImages>,
}

impl std::fmt::Debug for ImageCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ImageCache")
            .field("images", &self.images)
            .finish()
    }
}

impl Default for ImageCache {
    fn default() -> Self {
        Self::new(ImageCacheConfig::default())
    }
}

impl ImageCache {
    /// An empty cache that keeps and decodes images as `config` says.
    #[must_use]
    pub fn new(config: ImageCacheConfig) -> Self {
        Self {
            images: Arc::new(loads::DecodedImages::new(
                config.budget,
                config.decode_threads,
            )),
        }
    }

    /// Loads and decodes `source` on `services`, keeping at least the size
    /// `request` asks for.
    ///
    /// The cache keeps one entry per source: its largest decode, with the
    /// source's size, and while that decode is below the source, the encoded
    /// bytes it was decoded from (ADR-0422 §4). An entry that covers the
    /// request is returned at once and made most recently used; one that
    /// does not keeps its place in the eviction order. A request
    /// for a source already loading joins that load: the decode runs once,
    /// after the source's size is read, at the per-axis largest size of the
    /// requests joined by then, and a request that joins after the decode
    /// chose its size is asked again once the load succeeds. Otherwise the
    /// file is read, or the URL fetched with the source's client, on the IO
    /// lane of the services' lanes and decoded on their compute lane, at most
    /// [`ImageCacheConfig::decode_threads`] decodes at a time. A request is
    /// sent from the IO lane and driven by its client, so the lane needs no
    /// async runtime of its own.
    ///
    /// A request larger than its source's entry upgrades it: the decode runs
    /// from the kept bytes with no fetch, or fetches again once memory
    /// pressure dropped them, and keeps at least the entry's size, so every
    /// request the entry covered stays covered. A source has at most one load
    /// in flight, so at most one upgrade. An upgrade whose source answers
    /// another size than the entry's (a file rewritten, a URL that answers
    /// another image) keeps the entry and answers it. An upgrade that fails
    /// answers its error to the requests waiting on it and leaves the entry
    /// in place, still served to every request it covers.
    ///
    /// `request` is asked for its size on the compute lane, under
    /// containment of its own: one that panics fails this load alone with
    /// [`ImageLoadErrorKind::Panicked`](crate::ImageLoadErrorKind::Panicked),
    /// is left out of the decode's size, and the requests joined to it get
    /// the decode. Only when every joined request panicked does the decode
    /// not run, each answering its own panic. A request that joined after
    /// the decode chose its size is asked again once the load succeeds or
    /// fails on those panics, which were not its own; any other failure is
    /// the source's, and it answers that failure.
    ///
    /// The entry is kept within [`ImageCacheConfig::budget`]; failures are
    /// not kept, so a later request retries.
    ///
    /// With no lanes, or lanes too full or unable to take the load, it runs
    /// inside the returned [`ImageLoad`], on the thread that polls it.
    ///
    /// The load is the cache's, shared by every request for `source`:
    /// dropping one [`ImageLoad`] leaves it running for the rest, and dropping
    /// the last cancels it (a file is read in chunks and stops at the next
    /// one, a request is dropped, and a decode that has not started never
    /// runs). A load dropped unfinished by the lanes or the request it ran in
    /// is taken over by the next request still waiting, on that request's
    /// services. Loads start reading in the order they were requested, up to
    /// four per decode thread; a decode slot goes to the earliest-requested
    /// load whose bytes are ready, never held for one still fetching.
    ///
    /// # Errors
    ///
    /// The load resolves to an [`ImageLoadError`](crate::ImageLoadError)
    /// whose [`kind`](crate::ImageLoadError::kind) says why: the file is
    /// missing, not a regular file, too large or unreadable; the request
    /// failed or answered a status other than 2xx; the bytes did not decode;
    /// the lanes are shutting down; the load panicked, or `request` did when
    /// asked for its size; or the lanes kept dropping it unfinished.
    pub fn load(
        &self,
        source: &ImageSource,
        request: &ImageRequest,
        services: &LoadServices,
    ) -> ImageLoad {
        self.images
            .load(source.clone(), request.clone(), services.clone())
    }

    /// The entry this cache keeps for `source`, made most recently used, when
    /// it covers `request`: the synchronous probe a frame makes before
    /// starting a load. An entry that does not cover it keeps its place in
    /// the eviction order.
    ///
    /// `request` runs on this thread, contained: one that panics answers
    /// `None`, its payload is discarded, and the panic does not unwind into
    /// the caller.
    #[must_use]
    pub fn get(&self, source: &ImageSource, request: &ImageRequest) -> Option<DecodedImage> {
        self.images.cached(source, request)
    }
}

/// Under memory pressure the cache gives back first the encoded bytes its
/// entries keep, then entries by recency: moderate pressure trims them to
/// half of [`ImageCacheConfig::budget`], critical pressure drops them all.
/// Images already given out keep their pixels, and loads in flight finish
/// into the cache without the encoded bytes they decoded.
impl ReclaimMemory for ImageCache {
    fn reclaim(&self, level: MemoryPressureLevel) {
        self.images.reclaim(level);
    }
}
