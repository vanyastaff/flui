//! [`ImageProvider`] trait and built-in implementations for the
//! [`Image`](crate::Image) widget.
//!
//! # Sync baseline, two ways off the owner thread
//!
//! [`ImageProvider::resolve`] is synchronous and remains the required
//! baseline. A provider that also returns a [`cache_key`](ImageProvider::cache_key)
//! is resolved by a subscription instead, and leaves the owner thread in one
//! of two ways:
//!
//! - [`resolve_async`](ImageProvider::resolve_async): a future of the
//!   provider's own, handed the UI runtime's background lanes and, with the
//!   `images` feature, its image cache. `MemoryImage`, `FileImage`,
//!   `AssetImage` and `NetworkImage` take this way: the cache reads and
//!   decodes on those lanes, and every equal source in one UI runtime
//!   shares one decode (ADR-0387).
//! - [`decode_job`](ImageProvider::decode_job): a [`DecodeJob`] the widget
//!   runs through the UI runtime's background capability, reading on the IO
//!   lane and decoding on the compute lane, for a custom provider with no
//!   cache of its own to share.
//!
//! A provider with no key, such as [`DirectImageProvider`], resolves inline
//! on every build.
//!
//! FLUI's `Image` widget is a one-shot resolver, not an image stream: it has
//! no chunk/progress events and no multi-frame (animated-image) support,
//! because the `Image` view is single-frame. To revisit when
//! animated images land.
//!
//! # Deferred functionality
//!
//! Not yet built (tracked, not silently missing): frame, loading and error
//! builders (an error currently renders the same empty box as no data, with a
//! `tracing::warn!`) and font unification.
//!
//! # The size a decode keeps
//!
//! [`Image`](crate::Image) asks each load for the size its layout shows, as an
//! [`ImageRequest`] (ADR-0422): `resolve_async`, `cached` and `decode_job`
//! take it and answer a [`DecodedImage`], the pixels and the size of the
//! source they were decoded from. A provider that cannot choose a size
//! answers its full decode ([`DecodedImage::full`]) and stays correct: the
//! widget lays out by the source size and draws whatever pixels it is given
//! over it.

use std::future::Future;
use std::pin::Pin;
#[cfg(feature = "images")]
use std::sync::Arc;

use thiserror::Error;

use flui_painting::paint::{DecodedImage, Image as PixelImage, ImageRequest};
use flui_platform::http::Http;
use flui_view::background::Background;

use super::cache_key::ImageCacheKey;

/// What a provider's own loader runs on: the UI runtime's background lanes,
/// the host's HTTP client and, with the `images` feature, the UI
/// runtime's image cache, as [`Image`](crate::Image) acquired them in
/// `create_state`. Each is absent on a host that does not provide it.
///
/// Cheap to clone. A caller outside a widget builds one from what it has.
#[derive(Clone, Debug, Default)]
pub struct ImageServices {
    background: Option<Background>,
    http: Option<Http>,
    #[cfg(feature = "images")]
    image_cache: Option<Arc<flui_assets::ImageCache>>,
    #[cfg(feature = "images")]
    asset_bundle: Option<flui_platform::assets::AssetBundle>,
    /// The level the cache's loads wait at: the `Image` widget's, which it
    /// raises once its image is painted (ADR-0431). `None` waits as visible.
    #[cfg(feature = "images")]
    priority: Option<flui_assets::SharedPriority>,
}

impl ImageServices {
    /// No lanes, no HTTP client, no image cache and no asset bundle.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Keep and share decoded images in `cache`.
    #[cfg(feature = "images")]
    #[must_use = "the builder returns the updated services"]
    pub fn with_image_cache(mut self, cache: Arc<flui_assets::ImageCache>) -> Self {
        self.image_cache = Some(cache);
        self
    }

    /// The image cache, if the host keeps one
    /// (`flui_assets::ImageCacheCapability`).
    #[cfg(feature = "images")]
    #[must_use]
    pub fn image_cache(&self) -> Option<&Arc<flui_assets::ImageCache>> {
        self.image_cache.as_ref()
    }

    /// Read the application's assets through `bundle`.
    #[cfg(feature = "images")]
    #[must_use = "the builder returns the updated services"]
    pub fn with_asset_bundle(mut self, bundle: flui_platform::assets::AssetBundle) -> Self {
        self.asset_bundle = Some(bundle);
        self
    }

    /// The application's asset bundle, if the host provides one
    /// (`flui_platform::assets::AssetBundleCapability`).
    #[cfg(feature = "images")]
    #[must_use]
    pub fn asset_bundle(&self) -> Option<&flui_platform::assets::AssetBundle> {
        self.asset_bundle.as_ref()
    }

    /// Run on `background`'s lanes.
    #[must_use = "the builder returns the updated services"]
    pub fn with_background(mut self, background: Background) -> Self {
        self.background = Some(background);
        self
    }

    /// Fetch with `http`.
    #[must_use = "the builder returns the updated services"]
    pub fn with_http(mut self, http: Http) -> Self {
        self.http = Some(http);
        self
    }

    /// The background lanes, if the host has them.
    #[must_use]
    pub fn background(&self) -> Option<&Background> {
        self.background.as_ref()
    }

    /// The HTTP client, if the host has one.
    #[must_use]
    pub fn http(&self) -> Option<&Http> {
        self.http.as_ref()
    }

    /// The lanes as a `flui-assets` load takes them; the HTTP client goes
    /// into the network source instead.
    #[cfg(feature = "images")]
    pub(crate) fn load_services(&self) -> flui_assets::LoadServices {
        let mut services = flui_assets::LoadServices::new();
        if let Some(background) = &self.background {
            services = services.lanes(Arc::clone(background.executor()));
        }
        if let Some(priority) = &self.priority {
            services = services.priority(priority.clone());
        }
        services
    }

    /// Wait for the cache's slots at the level `priority` holds.
    #[cfg(feature = "images")]
    #[must_use = "the builder returns the updated services"]
    pub(crate) fn priority(mut self, priority: flui_assets::SharedPriority) -> Self {
        self.priority = Some(priority);
        self
    }

    /// `source` loaded through the image cache on these lanes, keeping at
    /// least the size `request` asks for: the kept entry when it covers the
    /// request, or the load in flight for an equal source, else a new load.
    /// Without a cache it fails with
    /// [`ImageProviderError::ImageCacheUnavailable`] and reads nothing.
    #[cfg(feature = "images")]
    pub(crate) fn load(
        &self,
        source: &flui_assets::ImageSource,
        request: &ImageRequest,
    ) -> Resolving {
        let Some(cache) = self.image_cache() else {
            let image = source.to_string();
            return Box::pin(
                async move { Err(ImageProviderError::ImageCacheUnavailable { image }) },
            );
        };
        self.load_through(cache, source, request)
    }

    /// `source` loaded through the image cache, or, on a host that keeps
    /// none, through a cache of its own with a budget of zero: the image
    /// still shows, decoded again for each request.
    #[cfg(feature = "images")]
    pub(crate) fn load_or_decode_alone(
        &self,
        source: &flui_assets::ImageSource,
        request: &ImageRequest,
    ) -> Resolving {
        if let Some(cache) = self.image_cache() {
            return self.load_through(cache, source, request);
        }
        let alone =
            flui_assets::ImageCache::new(flui_assets::ImageCacheConfig::default().budget(0));
        self.load_through(&alone, source, request)
    }

    #[cfg(feature = "images")]
    fn load_through(
        &self,
        cache: &flui_assets::ImageCache,
        source: &flui_assets::ImageSource,
        request: &ImageRequest,
    ) -> Resolving {
        let load = cache.load(source, request, &self.load_services());
        Box::pin(async move {
            load.await
                .map_err(|error| ImageProviderError::from_load_error(&error))
        })
    }
}

/// What [`ImageProvider::resolve_async`] answers.
#[cfg(feature = "images")]
pub(crate) type Resolving =
    Pin<Box<dyn Future<Output = Result<DecodedImage, ImageProviderError>> + Send + 'static>>;

/// Describes how to obtain a decoded image, synchronously or asynchronously.
///
/// The [`Image`](crate::Image) widget calls [`cache_key`](Self::cache_key) to
/// decide which path to take: `None` means synchronous-only, and it calls
/// [`resolve`](Self::resolve) when creating or updating its render object;
/// `Some(key)` means it probes [`cached`](Self::cached) when it mounts or the
/// key changes and, once its first layout tells it the size it shows, loads
/// through [`decode_job`](Self::decode_job) or
/// [`resolve_async`](Self::resolve_async) for as long as it stays mounted with
/// that key, asking again for a larger [`ImageRequest`] when its layout grows
/// past the pixels it holds (ADR-0422); in a context with no post-frame
/// queue, where no layout can be heard after its frame, it loads the whole
/// source when it mounts. On error the widget keeps what it shows (an empty
/// box before the first answer), no panic, but a `tracing::warn!` so the
/// failure is observable. A panic in [`cached`](Self::cached),
/// [`decode_job`](Self::decode_job), [`resolve_async`](Self::resolve_async)
/// or the future it returned is recorded as that load's failure, so the
/// load is not asked again until the key changes or the widget remounts,
/// and is then raised again. A panic in `cache_key` is not contained: it
/// unwinds through the lifecycle hook that asked (`init_state` or
/// `did_update_view`), and an update whose new provider panics there keeps
/// the old provider.
///
/// # Object safety
///
/// This trait is object-safe and intended to be stored as
/// `Rc<dyn ImageProvider>` inside [`Image`](crate::Image).
pub trait ImageProvider: std::fmt::Debug {
    /// Synchronously decode and return the image at its source's size.
    ///
    /// Called on every widget rebuild for a provider whose
    /// [`cache_key`](Self::cache_key) is `None`. For expensive providers
    /// (file I/O, decoding), pre-decode once and supply the result via
    /// [`DirectImageProvider`] or [`Image::from_image`](crate::Image::from_image).
    ///
    /// # Errors
    ///
    /// Returns [`ImageProviderError`] on I/O or decode failure.
    /// [`Image`](crate::Image) renders an empty box on error rather than
    /// propagating or panicking.
    fn resolve(&self) -> Result<PixelImage, ImageProviderError>;

    /// Asynchronously decode the image, keeping at least the size `request`
    /// asks for.
    ///
    /// The default implementation is sync-in-async-clothing: it evaluates
    /// [`resolve`](Self::resolve) (blocking) at the poll site, on whatever
    /// thread polls the returned future (the same thread [`resolve`](Self::resolve)
    /// would have run on today), and answers the full decode, which covers
    /// every request. Override this to genuinely move work off thread; a
    /// provider that does so should also override
    /// [`cache_key`](Self::cache_key) to return `Some`, or [`Image`](crate::Image)
    /// never calls this method at all.
    ///
    /// `services` are the UI runtime's background lanes and the host's HTTP
    /// client, for a provider whose loader runs its own work on them;
    /// [`Image`](crate::Image) leaves out what its host does not provide, and
    /// a caller outside a widget passes what it has. `request` sizes the
    /// decode from the source's size ([`ImageRequest::decode_size`]); a
    /// provider that cannot choose a size answers its full decode.
    fn resolve_async(
        &self,
        services: &ImageServices,
        request: &ImageRequest,
    ) -> Pin<Box<dyn Future<Output = Result<DecodedImage, ImageProviderError>> + Send + 'static>>
    {
        let _ = (services, request);
        Box::pin(std::future::ready(self.resolve().map(DecodedImage::full)))
    }

    /// The decoded image available without leaving the calling thread that
    /// covers `request`, if any: the probe [`Image`](crate::Image) makes
    /// when it mounts or its key changes, so a hit renders in the same frame
    /// with no placeholder. `Image` probes before its first layout, with a
    /// request any decode covers; a hit is shown whatever its size, and a
    /// load follows only if the size the layout shows exceeds it.
    ///
    /// Must not block. The default `None` always waits for a load.
    fn cached(&self, services: &ImageServices, request: &ImageRequest) -> Option<DecodedImage> {
        let _ = (services, request);
        None
    }

    /// The subscription identity for asynchronous resolution, or `None` to
    /// stay on the synchronous-only path.
    ///
    /// With the default `None`, [`Image`](crate::Image) never probes
    /// [`cached`](Self::cached), never starts a load, and calls
    /// [`resolve`](Self::resolve) on every build. A provider whose source
    /// costs a read or a decode returns a key, and `Image` resolves it once
    /// per key and size step, through [`decode_job`](Self::decode_job) or
    /// else [`resolve_async`](Self::resolve_async).
    fn cache_key(&self) -> Option<ImageCacheKey> {
        None
    }

    /// The work that resolves this provider off the owner thread, run through
    /// the UI runtime's background lanes, keeping at least the size
    /// `request` asks for.
    ///
    /// Asked for each load, before [`resolve_async`](Self::resolve_async),
    /// and only when [`cache_key`](Self::cache_key) is `Some`. The default
    /// `None` leaves resolution to `resolve_async`.
    ///
    /// On a host without background lanes `Image` runs the job on the owner
    /// thread instead, so the image still shows (at the cost of a frame).
    fn decode_job(&self, request: &ImageRequest) -> Option<DecodeJob> {
        let _ = request;
        None
    }
}

/// The result of one step of a [`DecodeJob`].
type StepResult<T> = Result<T, ImageProviderError>;

/// Work that turns a provider's source into a decoded image, split by the
/// lane each step belongs on: blocking or awaiting reads on the IO lane,
/// decoding on the compute lane.
///
/// Returned from [`ImageProvider::decode_job`]. Its steps are chosen through
/// its constructors and stay opaque, so a new kind of step (a progressive
/// decode, a GPU upload) is a new constructor rather than a change to every
/// provider.
pub struct DecodeJob {
    steps: DecodeSteps,
}

enum DecodeSteps {
    Decode(Box<dyn FnOnce() -> StepResult<DecodedImage> + Send>),
    ReadThenDecode {
        read: Pin<Box<dyn Future<Output = StepResult<Vec<u8>>> + Send>>,
        decode: Box<dyn FnOnce(Vec<u8>) -> StepResult<DecodedImage> + Send>,
    },
}

impl DecodeJob {
    /// Decodes a source the provider already holds, on the compute lane,
    /// answering the pixels with the size of the source they were decoded
    /// from ([`DecodedImage::full`] for a decode at the source's size).
    pub fn decode(decode: impl FnOnce() -> StepResult<DecodedImage> + Send + 'static) -> Self {
        Self {
            steps: DecodeSteps::Decode(Box::new(decode)),
        }
    }

    /// Reads the source on the IO lane, then decodes what it read on the
    /// compute lane.
    ///
    /// `read` may block for as long as an IO read does (a file) or await (a
    /// socket); it never runs on the compute lane, where a blocking read
    /// would hold a decode worker.
    pub fn read_then_decode(
        read: impl Future<Output = StepResult<Vec<u8>>> + Send + 'static,
        decode: impl FnOnce(Vec<u8>) -> StepResult<DecodedImage> + Send + 'static,
    ) -> Self {
        Self {
            steps: DecodeSteps::ReadThenDecode {
                read: Box::pin(read),
                decode: Box::new(decode),
            },
        }
    }

    /// The job as a future polled on the owner thread: through `background`'s
    /// lanes when there is one, else step by step on the owner thread.
    /// Dropping the future cancels the step in flight.
    pub(super) fn run(
        self,
        background: Option<Background>,
    ) -> Pin<Box<dyn Future<Output = StepResult<DecodedImage>>>> {
        let Some(background) = background else {
            return Box::pin(async move {
                match self.steps {
                    DecodeSteps::Decode(decode) => decode(),
                    DecodeSteps::ReadThenDecode { read, decode } => decode(read.await?),
                }
            });
        };
        Box::pin(async move {
            match self.steps {
                DecodeSteps::Decode(decode) => background
                    .compute(decode)
                    .into_future()
                    .await
                    .map_err(ImageProviderError::Background)?,
                DecodeSteps::ReadThenDecode { read, decode } => {
                    let bytes = background
                        .io(read)
                        .into_future()
                        .await
                        .map_err(ImageProviderError::Background)??;
                    background
                        .compute(move || decode(bytes))
                        .into_future()
                        .await
                        .map_err(ImageProviderError::Background)?
                }
            }
        })
    }
}

impl std::fmt::Debug for DecodeJob {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let steps = match self.steps {
            DecodeSteps::Decode(_) => "decode",
            DecodeSteps::ReadThenDecode { .. } => "read_then_decode",
        };
        f.debug_struct("DecodeJob").field("steps", &steps).finish()
    }
}

/// Errors returned by [`ImageProvider::resolve`] and
/// [`ImageProvider::resolve_async`].
#[derive(Debug, Clone, Error)]
#[non_exhaustive]
pub enum ImageProviderError {
    /// The encoded bytes could not be decoded.
    #[error("image decode failed: {reason}")]
    DecodeFailed {
        /// Human-readable description of the decode failure.
        reason: String,
    },

    /// The provider only supports asynchronous resolution
    /// ([`ImageProvider::resolve_async`]); a synchronous
    /// [`resolve`](ImageProvider::resolve) call found no cached result to
    /// fall back on.
    ///
    /// This is not a transient failure — it is `resolve`'s honest answer for
    /// a provider whose source (an unloaded asset, an unread file, an unfetched URL) cannot
    /// be read without leaving the calling thread. [`Image`](crate::Image)
    /// never hits this path: it dispatches on
    /// [`cache_key`](ImageProvider::cache_key) to call `resolve_async`
    /// instead. A caller invoking `resolve` directly on such a provider awaits
    /// `resolve_async` with the services it has, or pre-decodes the image and
    /// supplies it via [`Image::from_image`](crate::Image::from_image).
    #[error("`{provider_name}` has no synchronously available result; use resolve_async")]
    RequiresAsyncResolve {
        /// Name of the async-only provider.
        provider_name: &'static str,
    },

    /// No image is at the source: an asset the bundle does not hold, a file
    /// missing from its path, or a URL that names nothing. `path` is the
    /// source as `flui_assets::ImageSource` prints it: an asset key, a URL or
    /// a file path.
    #[error("image source not found: {path}")]
    SourceNotFound {
        /// The asset key, URL or file path that names nothing.
        path: String,
    },

    /// The underlying `flui-assets` load failed for a reason other than "not
    /// found" — a read error, a failed HTTP request, an unsupported format,
    /// or any other asset-loading failure surfaced by `flui-assets`.
    ///
    /// Distinct from [`DecodeFailed`](Self::DecodeFailed): this means the
    /// load itself failed, so bytes may never have reached a decoder at all
    /// — reporting it as a decode failure would misdiagnose the cause (e.g.
    /// a refused network connection is not a decode problem).
    #[error("failed to load image source: {reason}")]
    AssetLoadFailed {
        /// The `flui_assets::ImageLoadError`'s message.
        reason: String,
    },

    /// A network image was requested where the host provides no HTTP
    /// client; nothing was sent.
    #[error("no HTTP client to fetch `{url}`")]
    HttpUnavailable {
        /// The URL that was not fetched.
        url: String,
    },

    /// An image that loads through the image cache (an asset, a URL, bytes in
    /// memory, a file) was requested where the host keeps no image
    /// cache (`flui_assets::ImageCacheCapability`); nothing was read.
    #[error("no image cache to load `{image}` through")]
    ImageCacheUnavailable {
        /// The asset key or URL that was not loaded.
        image: String,
    },

    /// An asset image was requested where the host provides no asset bundle
    /// (`flui_platform::assets::AssetBundleCapability`); nothing was read.
    #[cfg(feature = "images")]
    #[error("no asset bundle to read `{key}` from")]
    AssetBundleUnavailable {
        /// The asset key that was not read.
        key: String,
    },

    /// An asset image names a key no bundle holds: one
    /// `flui_platform::assets::AssetKey::try_new` refuses (an absolute
    /// path, a `..` segment); nothing was read.
    #[cfg(feature = "images")]
    #[error("`{key}` is not an asset key: {reason}")]
    InvalidAssetKey {
        /// The key as written.
        key: String,
        /// Why it names no asset.
        reason: flui_platform::assets::AssetKeyError,
    },

    /// A [`DecodeJob`] step ended without an answer: its lane refused it, it
    /// panicked, or the UI runtime ended first.
    #[error("image decode did not finish: {0}")]
    Background(flui_view::background::BackgroundError),
}

impl ImageProviderError {
    /// The variant name, with no interpolated path or reason.
    ///
    /// `Display` deliberately names the file that failed, because that is what
    /// a developer reading an error needs. That makes it unsuitable for a
    /// `tracing` field: an image path is usually a document the user chose, and
    /// a field is world-readable in Apple's unified log and in logcat. Log this
    /// instead, and let the path reach the developer through the error value.
    #[must_use]
    pub fn kind(&self) -> &'static str {
        match self {
            Self::DecodeFailed { .. } => "decode-failed",
            Self::RequiresAsyncResolve { .. } => "requires-async-resolve",
            Self::SourceNotFound { .. } => "source-not-found",
            Self::AssetLoadFailed { .. } => "asset-load-failed",
            Self::HttpUnavailable { .. } => "http-unavailable",
            Self::ImageCacheUnavailable { .. } => "image-cache-unavailable",
            #[cfg(feature = "images")]
            Self::AssetBundleUnavailable { .. } => "asset-bundle-unavailable",
            #[cfg(feature = "images")]
            Self::InvalidAssetKey { .. } => "invalid-asset-key",
            Self::Background(_) => "background",
        }
    }
}

/// Maps a failed `flui-assets` load onto the [`ImageProviderError`] its kind
/// names: a missing asset is [`SourceNotFound`](ImageProviderError::SourceNotFound),
/// bytes that did not decode are [`DecodeFailed`](ImageProviderError::DecodeFailed),
/// and every other failure (a read error, a failed request, refused lanes, a
/// panic) is [`AssetLoadFailed`](ImageProviderError::AssetLoadFailed) with the
/// error's message. Every keyed provider maps its cache load through it.
#[cfg(feature = "images")]
impl ImageProviderError {
    pub(crate) fn from_load_error(error: &flui_assets::ImageLoadError) -> Self {
        match error.kind() {
            flui_assets::ImageLoadErrorKind::NotFound => Self::SourceNotFound {
                path: error.image().to_string(),
            },
            flui_assets::ImageLoadErrorKind::Decode(decode) => Self::DecodeFailed {
                reason: decode.to_string(),
            },
            _ => Self::AssetLoadFailed {
                reason: error.to_string(),
            },
        }
    }
}

/// An [`ImageProvider`] backed by an already-decoded [`PixelImage`].
///
/// [`resolve`](ImageProvider::resolve) is O(1): the pixel buffer is
/// `Arc`-backed, so cloning the handle is a reference-count bump. Use this
/// for images decoded at startup, loaded ahead of time, or constructed
/// procedurally.
///
/// Prefer [`Image::from_image`](crate::Image::from_image) as the ergonomic
/// constructor.
#[derive(Debug, Clone)]
pub struct DirectImageProvider {
    decoded: PixelImage,
}

impl DirectImageProvider {
    /// Creates a provider that returns `decoded` on every [`resolve`](ImageProvider::resolve) call.
    pub fn new(decoded: PixelImage) -> Self {
        Self { decoded }
    }
}

impl ImageProvider for DirectImageProvider {
    fn resolve(&self) -> Result<PixelImage, ImageProviderError> {
        Ok(self.decoded.clone())
    }
}
