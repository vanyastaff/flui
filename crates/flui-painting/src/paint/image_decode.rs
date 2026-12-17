//! Encoded image bytes (PNG, JPEG, GIF, `KTX 2.0`) decoded into an RGBA8 [`Image`] at
//! the source's size or reduced to a smaller one, with the decoded size
//! bounded before any pixel is decoded.

use super::image::Image;
use super::image_request::DecodedImage;
use super::ktx2::{KTX2_MAGIC, Ktx2Image};

/// The largest image a decode produces, in RGBA8 bytes: 256 MiB (a 64 MP
/// image), and 128 MiB (32 MP) on Android, iOS and the web.
///
/// Checked against the header's dimensions before any pixel is decoded, both
/// at the image's own depth (the decoder's buffer: eight bytes a pixel for a
/// 16-bit RGBA PNG) and as the RGBA8 copy, and given to the decoder as its
/// allocation limit, so an image that compresses small but decodes huge is
/// refused instead of allocating. The limit bounds
/// each block a decode asks for, not their sum: a decode near the limit holds
/// several at once (a decoder's working planes, its buffer, the RGBA8 copy,
/// and for a reduced decode its premultiplied copy and one filter pass).
#[cfg(any(target_os = "android", target_os = "ios", target_arch = "wasm32"))]
pub const MAX_DECODED_IMAGE_BYTES: u64 = 128 * 1024 * 1024;
/// The largest image a decode produces, in RGBA8 bytes: 256 MiB (a 64 MP
/// image), and 128 MiB (32 MP) on Android, iOS and the web.
///
/// Checked against the header's dimensions before any pixel is decoded, both
/// at the image's own depth (the decoder's buffer: eight bytes a pixel for a
/// 16-bit RGBA PNG) and as the RGBA8 copy, and given to the decoder as its
/// allocation limit, so an image that compresses small but decodes huge is
/// refused instead of allocating. The limit bounds
/// each block a decode asks for, not their sum: a decode near the limit holds
/// several at once (a decoder's working planes, its buffer, the RGBA8 copy,
/// and for a reduced decode its premultiplied copy and one filter pass).
#[cfg(not(any(target_os = "android", target_os = "ios", target_arch = "wasm32")))]
pub const MAX_DECODED_IMAGE_BYTES: u64 = 256 * 1024 * 1024;

/// Why encoded bytes did not decode into an [`Image`].
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ImageDecodeError {
    /// The image would decode past [`MAX_DECODED_IMAGE_BYTES`]; nothing was
    /// decoded.
    #[error(
        "the decoded image would take {requested} bytes, larger than the {limit} a decode takes"
    )]
    TooLarge {
        /// The bytes the header's dimensions ask for, in the larger of the
        /// decoder's buffer at the image's own depth and the RGBA8 copy,
        /// saturated at `u64::MAX`; `u64::MAX` too when the decoder refused an
        /// allocation past the limit before the dimensions were read.
        requested: u64,
        /// [`MAX_DECODED_IMAGE_BYTES`].
        limit: u64,
    },
    /// The bytes are not an image in a format this build decodes, or are
    /// broken.
    #[error("the image does not decode: {0}")]
    Malformed(String),
}

impl Image {
    /// Decode encoded image bytes (PNG, JPEG, GIF or a `KTX 2.0` container,
    /// told apart by their content) into RGBA8 pixels.
    ///
    /// A `KTX 2.0` image keeps its blocks and mip levels for the GPU upload
    /// ([`ImageContent::Ktx2`](super::ImageContent::Ktx2)) and decodes none of
    /// them here: a container whose format this build cannot decode on the CPU
    /// loads, and is refused at an upload to a device without the format
    /// (ADR-0474).
    ///
    /// CPU-bound and synchronous: call it off the frame path.
    ///
    /// # Errors
    ///
    /// [`ImageDecodeError::TooLarge`] when the header's dimensions ask for more
    /// than [`MAX_DECODED_IMAGE_BYTES`] at the image's own depth or as RGBA8,
    /// before any pixel is decoded;
    /// [`ImageDecodeError::Malformed`] for bytes that are not such an image.
    pub fn decode(bytes: &[u8]) -> Result<Self, ImageDecodeError> {
        if let Some(image) = decode_ktx2(bytes) {
            return image;
        }
        let decoded = decode_full(bytes)?;
        let rgba = decoded.into_rgba8();
        let (width, height) = rgba.dimensions();
        Self::try_from_rgba8(width, height, rgba.into_raw())
            .map_err(|error| ImageDecodeError::Malformed(error.to_string()))
    }

    /// Decode encoded image bytes and keep them at the size `size_for`
    /// answers for the source's size in pixels, each axis clamped to
    /// `1..=source`: the source decodes in full under
    /// [`decode`](Self::decode)'s limits, then reduces in premultiplied
    /// alpha (ADR-0422 §7).
    ///
    /// `size_for` runs once, on this thread, after the source has decoded;
    /// bytes that do not decode fail before it runs.
    ///
    /// A `KTX 2.0` container keeps its source size whatever `size_for`
    /// answers: its blocks do not reduce without being encoded again.
    ///
    /// # Errors
    ///
    /// As [`decode`](Self::decode).
    pub fn decode_at(
        bytes: &[u8],
        size_for: impl FnOnce((u32, u32)) -> (u32, u32),
    ) -> Result<DecodedImage, ImageDecodeError> {
        if let Some(image) = decode_ktx2(bytes) {
            let pixels = image?;
            let source_size = (pixels.width(), pixels.height());
            // Blocks do not reduce without being encoded again: the source
            // keeps its own size, which covers every size asked. `size_for`
            // still runs once, as for any source.
            let _kept_whole = size_for(source_size);
            return Ok(DecodedImage {
                pixels,
                source_size,
            });
        }
        let decoded = decode_full(bytes)?;
        let source_size = (decoded.width(), decoded.height());
        let (width, height) = size_for(source_size);
        let target = (
            width.clamp(1, source_size.0.max(1)),
            height.clamp(1, source_size.1.max(1)),
        );
        let rgba = if target == source_size {
            decoded.into_rgba8()
        } else {
            let translucent = decoded.color().has_alpha();
            super::image_downscale::downscale(decoded.into_rgba8(), translucent, target)?
        };
        let (width, height) = rgba.dimensions();
        let pixels = Self::try_from_rgba8(width, height, rgba.into_raw())
            .map_err(|error| ImageDecodeError::Malformed(error.to_string()))?;
        Ok(DecodedImage {
            pixels,
            source_size,
        })
    }
}

/// The source decoded at its own size and depth, bounded before any pixel is
/// decoded.
fn decode_full(bytes: &[u8]) -> Result<image::DynamicImage, ImageDecodeError> {
    use image::ImageDecoder as _;

    let limit = MAX_DECODED_IMAGE_BYTES;
    let malformed = |error: image::ImageError| match error {
        image::ImageError::Limits(_) => ImageDecodeError::TooLarge {
            requested: u64::MAX,
            limit,
        },
        error => ImageDecodeError::Malformed(error.to_string()),
    };
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|error| ImageDecodeError::Malformed(error.to_string()))?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(limit);
    reader.limits(limits);
    let decoder = reader.into_decoder().map_err(malformed)?;
    let (width, height) = decoder.dimensions();
    // `u32::MAX² × 4` does not fit in a u64: it saturates.
    let rgba8 = u64::from(width)
        .checked_mul(u64::from(height))
        .and_then(|pixels| pixels.checked_mul(4))
        .unwrap_or(u64::MAX);
    // `from_decoder` first allocates one block of `total_bytes` (saturated
    // at `u64::MAX` by the decoder) for the pixels at their own depth,
    // which the decoder's allocation limit does not count: a 16-bit RGBA
    // PNG takes twice its RGBA8 copy there.
    let requested = rgba8.max(decoder.total_bytes());
    if requested > limit {
        return Err(ImageDecodeError::TooLarge { requested, limit });
    }
    image::DynamicImage::from_decoder(decoder).map_err(malformed)
}

/// The image a `KTX 2.0` container holds, or `None` for bytes that are not one: its blocks
/// and mip levels, kept for the GPU upload with no pixels ([`ImageContent::Ktx2`](super::ImageContent::Ktx2),
/// ADR-0474). The header's size is checked against [`MAX_DECODED_IMAGE_BYTES`] before any
/// level is read, so a level a reader decodes later stays under it too.
fn decode_ktx2(bytes: &[u8]) -> Option<Result<Image, ImageDecodeError>> {
    if !bytes.starts_with(&KTX2_MAGIC) {
        return None;
    }
    let header = |at: usize| {
        bytes
            .get(at..at + 4)
            .and_then(|field| <[u8; 4]>::try_from(field).ok())
            .map(u32::from_le_bytes)
    };
    let limit = MAX_DECODED_IMAGE_BYTES;
    Some((|| {
        let malformed =
            |error: super::ktx2::Ktx2Error| ImageDecodeError::Malformed(error.to_string());
        let (Some(width), Some(height)) = (header(20), header(24)) else {
            return Err(malformed(super::ktx2::Ktx2Error::InvalidHeader));
        };
        let requested = u64::from(width)
            .checked_mul(u64::from(height))
            .and_then(|pixels| pixels.checked_mul(4))
            .unwrap_or(u64::MAX);
        if requested > limit {
            return Err(ImageDecodeError::TooLarge { requested, limit });
        }
        let ktx2 = Ktx2Image::parse(bytes).map_err(malformed)?;
        Ok(Image::from_ktx2(ktx2))
    })())
}
