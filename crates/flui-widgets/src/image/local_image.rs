//! [`MemoryImage`] and [`FileImage`]: images the application holds as bytes
//! or names by a local path, decoded through the UI runtime's image cache.

use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;

use flui_assets::{EncodedImage, ImageSource};
use flui_painting::paint::Image as PixelImage;

use super::cache_key::ImageCacheKey;
use super::provider::{ImageProvider, ImageProviderError, ImageServices};

/// What `resolve_async` answers: the cache's load, or why there is none.
type Resolving = Pin<Box<dyn Future<Output = Result<PixelImage, ImageProviderError>> + Send>>;

/// Loads `source` through `services`' image cache, on its lanes.
fn load_through_cache(services: &ImageServices, source: &ImageSource) -> Resolving {
    let Some(cache) = services.image_cache() else {
        let image = source.to_string();
        return Box::pin(async move { Err(ImageProviderError::ImageCacheUnavailable { image }) });
    };
    let load = cache.load(source, &services.load_services());
    Box::pin(async move {
        load.await
            .map_err(|error| ImageProviderError::from_load_error(&error))
    })
}

/// An [`ImageProvider`] that decodes an encoded image (PNG, JPEG, GIF, …)
/// the application holds.
///
/// [`Image`](crate::Image) decodes it through its UI runtime's image cache
/// on the compute lane: equal bytes are one image wherever they are stored,
/// so every `Image::memory` of equal bytes in one UI runtime shares one
/// decode and its pixels, and a rebuild with equal bytes decodes nothing
/// again. [`resolve`](ImageProvider::resolve) decodes synchronously, for a
/// caller outside the widget.
///
/// Prefer [`Image::memory`](crate::Image::memory) as the ergonomic
/// constructor.
#[derive(Debug, Clone)]
pub struct MemoryImage {
    image: EncodedImage,
}

impl MemoryImage {
    /// Creates a provider that decodes `bytes`.
    ///
    /// Hashes the bytes once, and copies them unless they come as an
    /// `Arc<[u8]>`, so a rebuild that makes an equal provider is recognised
    /// without decoding.
    pub fn new(bytes: impl Into<Arc<[u8]>>) -> Self {
        Self {
            image: EncodedImage::new(bytes),
        }
    }

    /// Returns the raw encoded bytes this provider will decode.
    pub fn bytes(&self) -> &[u8] {
        self.image.bytes()
    }

    fn source(&self) -> ImageSource {
        ImageSource::memory(self.image.clone())
    }
}

impl ImageProvider for MemoryImage {
    fn resolve(&self) -> Result<PixelImage, ImageProviderError> {
        PixelImage::decode(self.image.bytes()).map_err(|error| ImageProviderError::DecodeFailed {
            reason: error.to_string(),
        })
    }

    /// Shares the cache's decoded image, or its load in flight, for equal
    /// bytes. Without a cache it fails with
    /// [`ImageProviderError::ImageCacheUnavailable`] and decodes nothing.
    fn resolve_async(&self, services: &ImageServices) -> Resolving {
        load_through_cache(services, &self.source())
    }

    fn cached(&self, services: &ImageServices) -> Option<PixelImage> {
        services.image_cache()?.get(&self.source())
    }

    fn cache_key(&self) -> Option<ImageCacheKey> {
        Some(ImageCacheKey::memory(self.image.clone()))
    }
}

/// An [`ImageProvider`] that reads and decodes a local image file.
///
/// [`Image`](crate::Image) reads the file on the IO lane through
/// `flui_platform::file::read_bounded` (a regular file only, refused past
/// `MAX_ENCODED_IMAGE_BYTES` before it is read whole) and decodes it on the
/// compute lane, through its UI runtime's image cache: every `Image::file`
/// of one path shares one decode. A file that changes on disk under the same
/// path shows its new content once its image leaves the cache and the
/// widget's key changes.
///
/// Prefer [`Image::file`](crate::Image::file) as the ergonomic constructor.
#[derive(Debug, Clone)]
pub struct FileImage {
    path: Arc<Path>,
}

impl FileImage {
    /// Creates a provider that reads and decodes the image at `path`.
    pub fn new(path: impl AsRef<Path>) -> Self {
        Self {
            path: Arc::from(path.as_ref()),
        }
    }

    /// Returns the path this provider will read.
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl ImageProvider for FileImage {
    /// Always [`ImageProviderError::RequiresAsyncResolve`]: a read blocks for
    /// as long as the disk does, so it runs on the IO lane, never on the
    /// calling thread.
    fn resolve(&self) -> Result<PixelImage, ImageProviderError> {
        Err(ImageProviderError::RequiresAsyncResolve {
            provider_name: "FileImage",
        })
    }

    /// Shares the cache's decoded image, or its load in flight, for this
    /// path. Without a cache it fails with
    /// [`ImageProviderError::ImageCacheUnavailable`] and reads nothing.
    fn resolve_async(&self, services: &ImageServices) -> Resolving {
        load_through_cache(services, &ImageSource::file(&self.path))
    }

    fn cached(&self, services: &ImageServices) -> Option<PixelImage> {
        services.image_cache()?.get(&ImageSource::file(&self.path))
    }

    fn cache_key(&self) -> Option<ImageCacheKey> {
        Some(ImageCacheKey::file(Arc::clone(&self.path)))
    }
}
