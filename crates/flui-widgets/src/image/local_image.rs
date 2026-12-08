//! [`MemoryImage`] and [`FileImage`]: images the application holds as bytes
//! or names by a local path, decoded through the UI runtime's image cache.

use std::path::Path;
use std::sync::Arc;

use flui_assets::{EncodedImage, ImageSource};
use flui_painting::paint::Image as PixelImage;
use flui_painting::paint::ImageRequest;

use super::cache_key::ImageCacheKey;
use super::provider::{ImageProvider, ImageProviderError, ImageServices, Resolving};

/// An [`ImageProvider`] that decodes an encoded image (PNG, JPEG, GIF, …)
/// the application holds.
///
/// [`Image`](crate::Image) decodes it through its UI runtime's image cache
/// on the compute lane: equal bytes are one image wherever they are stored,
/// so every `Image::memory` of equal bytes in one UI runtime shares one
/// decode and its pixels, and a rebuild with equal bytes decodes nothing
/// again. The cache keeps the encoded bytes alive beside the pixels while it
/// keeps the image, charged to its budget. [`resolve`](ImageProvider::resolve)
/// decodes synchronously, for a caller outside the widget.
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
    /// Copies the bytes into a shared buffer and hashes them once, so a
    /// rebuild that makes an equal provider is recognised without decoding.
    pub fn new(bytes: impl Into<Vec<u8>>) -> Self {
        Self {
            image: EncodedImage::new(bytes.into()),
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
    /// bytes. On a host that keeps no cache it decodes for this request
    /// alone, on the same lanes, and keeps nothing.
    fn resolve_async(&self, services: &ImageServices) -> Resolving {
        services.load_or_decode_alone(&self.source())
    }

    fn cached(&self, services: &ImageServices) -> Option<PixelImage> {
        services
            .image_cache()?
            .get(&self.source(), &ImageRequest::full())
            .map(|decoded| decoded.pixels)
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
/// of one path shares one decode. The image is kept under the path as given:
/// a file that changes on disk keeps showing the image decoded first, on a
/// remount too, until the cache evicts it or gives it back under memory
/// pressure.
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
    /// path. On a host that keeps no cache it reads and decodes for this
    /// request alone, on the same lanes, and keeps nothing.
    fn resolve_async(&self, services: &ImageServices) -> Resolving {
        services.load_or_decode_alone(&ImageSource::file(&self.path))
    }

    fn cached(&self, services: &ImageServices) -> Option<PixelImage> {
        services
            .image_cache()?
            .get(&ImageSource::file(&self.path), &ImageRequest::full())
            .map(|decoded| decoded.pixels)
    }

    fn cache_key(&self) -> Option<ImageCacheKey> {
        Some(ImageCacheKey::file(Arc::clone(&self.path)))
    }
}
