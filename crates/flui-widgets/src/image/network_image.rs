//! [`NetworkImage`] — an [`ImageProvider`] fetched with the host's HTTP
//! capability and decoded by `flui-assets`.

use std::sync::Arc;

use flui_assets::ImageSource;
use flui_painting::paint::Image as PixelImage;
use flui_painting::paint::{DecodedImage, ImageRequest};
use flui_platform::http::Keep;

use super::cache_key::ImageCacheKey;
use super::provider::{ImageProvider, ImageProviderError, ImageServices, Resolving};

/// An [`ImageProvider`] that fetches an image over HTTP/HTTPS with the
/// host's HTTP capability and decodes it through the UI runtime's
/// `flui-assets` image cache, off the calling thread.
///
/// Like [`AssetImage`](super::AssetImage), the decoded image is kept by the
/// cache [`Image`](crate::Image) acquired (`flui_assets::ImageCacheCapability`).
/// The request is sent from the UI runtime's IO lane with the HTTP client
/// `Image` acquired (`HttpCapability`). Cached responses and pending loads
/// are shared only by loads with the same cache, URL and client authority,
/// because two clients can be answered different images at an otherwise
/// identical URL.
///
/// Outside a browser the encoded picture lies on the user's disk too, as long
/// as its server lets one keep it, and the next start shows it at once: up to a
/// week out of date, while a newer one is fetched for the time after. For a person's
/// picture say [`keep(Keep::Never)`](Self::keep), or remove them all with
/// [`Http::forget_kept`](flui_platform::http::Http::forget_kept) as the person
/// signs out.
///
/// Prefer [`Image::network`](crate::Image::network) as the ergonomic
/// constructor.
#[derive(Debug, Clone)]
pub struct NetworkImage {
    url: Arc<str>,
    keep: Keep,
}

impl NetworkImage {
    /// Creates a provider that fetches `url` through the UI runtime's image
    /// cache on a decoded cache miss during asynchronous resolution.
    pub fn new(url: impl Into<String>) -> Self {
        Self {
            url: Arc::from(url.into()),
            keep: Keep::OldFirst,
        }
    }

    /// Say whether the host may keep the encoded picture on its disk;
    /// [`Keep::OldFirst`] unless said. The decoded one is the image cache's
    /// either way.
    #[must_use]
    pub fn keep(mut self, keep: Keep) -> Self {
        self.keep = keep;
        self
    }

    /// The URL this provider fetches.
    pub fn url(&self) -> &str {
        &self.url
    }
}

impl ImageProvider for NetworkImage {
    /// Always [`ImageProviderError::RequiresAsyncResolve`]: which decoded
    /// image is this provider's depends on the cache and the client that
    /// fetches it, and `resolve` has neither. [`cached`](ImageProvider::cached)
    /// probes with them.
    ///
    /// `NetworkImage` never performs a blocking network request here — see
    /// [`AssetImage::resolve`](super::AssetImage) for the same contract on
    /// the asset-file provider.
    fn resolve(&self) -> Result<PixelImage, ImageProviderError> {
        Err(ImageProviderError::RequiresAsyncResolve {
            provider_name: "NetworkImage",
        })
    }

    /// Reuses the cache's decoded image, or shares an in-flight load for
    /// the same URL and client authority. A hit refreshes recency without
    /// HTTP traffic. The request is sent with `services`' HTTP client from
    /// their IO lane, and the decode runs on their compute lane. Without a
    /// client it fails with [`ImageProviderError::HttpUnavailable`], and
    /// without a cache with [`ImageProviderError::ImageCacheUnavailable`];
    /// either way it sends nothing. Failed loads are not cached and a later
    /// request can retry. Dropping the future drops the request once no other
    /// request waits for it.
    fn resolve_async(&self, services: &ImageServices, request: &ImageRequest) -> Resolving {
        let Some(http) = services.http() else {
            let url = self.url.to_string();
            return Box::pin(async move { Err(ImageProviderError::HttpUnavailable { url }) });
        };
        let source = ImageSource::network(Arc::clone(&self.url), http).keep(self.keep);
        services.load(&source, request)
    }

    /// The cache's decoded image for this URL as `services`' client
    /// fetched it; `None` without a client or a cache.
    fn cached(&self, services: &ImageServices, request: &ImageRequest) -> Option<DecodedImage> {
        let http = services.http()?;
        services
            .image_cache()?
            .get(&ImageSource::network(Arc::clone(&self.url), http), request)
    }

    fn cache_key(&self) -> Option<ImageCacheKey> {
        Some(ImageCacheKey::network(Arc::clone(&self.url)))
    }
}
