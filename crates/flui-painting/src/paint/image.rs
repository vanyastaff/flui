//! Image handling types for painting.

use std::borrow::Cow;
use std::mem;
use std::sync::Arc;

use crate::{
    paint::{
        BlendMode,
        effects::ColorMatrix,
        image_range::{ImageRange, InvalidGainMap},
        ktx2::{Ktx2Error, Ktx2Image},
    },
    styling::Color,
};
use flui_foundation::geometry::Size;

/// What an [`Image`]'s allocation holds: one form or the other, never both
/// (ADR-0474).
#[derive(Debug)]
enum ImageInner {
    /// Pixels in `format`, `width * height * format.bytes_per_pixel()` bytes, and
    /// what they mean above SDR white, a gain map included: part of the image's
    /// identity, since it lives in the allocation [`Image::data_ptr`] names. Only
    /// decoded pixels carry a range (ADR-0477 §1).
    Pixels {
        data: Vec<u8>,
        format: ImagePixels,
        range: ImageRange,
    },
    /// A `KTX 2.0` container's blocks and levels, decoded only for an upload
    /// to a device without their format.
    Ktx2(Ktx2Image),
}

/// What an [`Image`] holds, as [`Image::content`] answers it: decoded pixels,
/// or the blocks of a `KTX 2.0` container that no one has decoded (ADR-0474).
///
/// # Examples
///
/// ```
/// use flui_painting::{paint::{Image, ImageContent}, styling::Color};
///
/// let image = Image::solid_color(2, 1, Color::RED);
/// let ImageContent::Pixels { bytes, .. } = image.content() else {
///     unreachable!("a solid colour is pixels");
/// };
/// assert_eq!(bytes, [255, 0, 0, 255, 255, 0, 0, 255]);
/// ```
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub enum ImageContent<'a> {
    /// Decoded pixels, row-major, in the format [`Image::pixels`] names.
    #[non_exhaustive]
    Pixels {
        /// `width * height` times [`ImagePixels::bytes_per_pixel`] bytes.
        bytes: &'a [u8],
    },
    /// The blocks and levels of a `KTX 2.0` container. A reader that needs
    /// pixels decodes the levels it reads with
    /// [`Ktx2Image::decode_level_rgba8`] and keeps them no longer than it reads them.
    Ktx2(&'a Ktx2Image),
}

impl<'a> ImageContent<'a> {
    /// The pixel bytes in the format [`Image::pixels`] names, or `None` for
    /// `KTX 2.0` blocks.
    #[inline]
    #[must_use]
    pub const fn pixel_bytes(self) -> Option<&'a [u8]> {
        match self {
            Self::Pixels { bytes } => Some(bytes),
            Self::Ktx2(_) => None,
        }
    }
}

/// How an [`Image`] stores its pixels (ADR-0470 §3): both straight-alpha, row-major,
/// in the working encoding (extended-range sRGB).
///
/// # Examples
///
/// ```
/// use flui_painting::{paint::{Image, ImagePixels}, styling::Color};
///
/// assert_eq!(Image::solid_color(2, 2, Color::RED).pixels(), ImagePixels::Rgba8);
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[non_exhaustive]
pub enum ImagePixels {
    /// Four bytes a pixel, each channel in `0..=255`: an image inside sRGB.
    #[default]
    Rgba8,
    /// Eight bytes a pixel, each channel an IEEE 754 half float, little-endian: an
    /// image wider than sRGB, whose channels leave `0.0..=1.0`.
    Rgba16Float,
}

impl ImagePixels {
    /// The bytes one pixel takes.
    #[inline]
    #[must_use]
    pub const fn bytes_per_pixel(self) -> usize {
        match self {
            Self::Rgba8 => 4,
            Self::Rgba16Float => 8,
        }
    }
}

/// The range of an image that carries none of its own: a `KTX 2.0` container.
static SDR_RANGE: ImageRange = ImageRange::Sdr;

/// A handle to an image resource.
///
/// This is an opaque handle that represents an image loaded into memory.
/// The actual image data is managed by the rendering backend.
///
/// # Examples
///
/// ```rust,ignore
/// use flui_painting::paint::Image;
///
/// // Images are typically created by image providers
/// let image = Image::from_rgba8(100, 100, vec![255; 100 * 100 * 4]);
/// println!("Image size: {}x{}", image.width(), image.height());
/// ```
#[derive(Clone, Debug)]
pub struct Image {
    /// The width of the image in pixels.
    width: u32,

    /// The height of the image in pixels.
    height: u32,

    /// Shared pixels or `KTX2` blocks (`16` bytes total for `Image`).
    inner: Arc<ImageInner>,
}

/// An image serializes as its size and either its pixels (`data`, in the
/// format `pixels` names) or its `KTX 2.0` container (`ktx2`), written without
/// supercompression.
#[cfg(feature = "serde")]
impl serde::Serialize for Image {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        // The size, and `pixels`, `data` and `range` or `ktx2`: a format that
        // writes the count (a CBOR map) takes the true one for each form.
        let fields = match &*self.inner {
            ImageInner::Pixels { .. } => 5,
            ImageInner::Ktx2(_) => 3,
        };
        let mut s = serializer.serialize_struct("Image", fields)?;
        s.serialize_field("width", &self.width)?;
        s.serialize_field("height", &self.height)?;
        match &*self.inner {
            ImageInner::Pixels {
                data,
                format,
                range,
            } => {
                s.serialize_field("pixels", format)?;
                s.serialize_field("data", data)?;
                s.serialize_field("range", range)?;
            }
            ImageInner::Ktx2(ktx2) => {
                let levels: Vec<&[u8]> = ktx2
                    .levels()
                    .iter()
                    .map(crate::paint::Ktx2MipLevel::bytes)
                    .collect();
                let container =
                    Ktx2Image::encode(ktx2.format(), ktx2.width(), ktx2.height(), &levels)
                        .map_err(serde::ser::Error::custom)?;
                s.serialize_field("ktx2", &container)?;
            }
        }
        s.end()
    }
}

#[cfg(feature = "serde")]
impl<'de> serde::Deserialize<'de> for Image {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        struct ImageRepr {
            width: u32,
            height: u32,
            #[serde(default)]
            pixels: Option<ImagePixels>,
            #[serde(default)]
            data: Option<Vec<u8>>,
            #[serde(default)]
            range: Option<ImageRange>,
            #[serde(default)]
            ktx2: Option<Vec<u8>>,
        }

        let repr = <ImageRepr as serde::Deserialize>::deserialize(deserializer)?;
        match (repr.data, repr.ktx2, repr.pixels, repr.range) {
            (Some(data), None, pixels, range) => {
                Self::try_from_pixels(repr.width, repr.height, data, pixels.unwrap_or_default())
                    .map_err(serde::de::Error::custom)?
                    .try_with_range(range.unwrap_or_default())
                    .map_err(serde::de::Error::custom)
            }
            (None, Some(container), None, None) => {
                let image = Self::from_ktx2_bytes(&container).map_err(serde::de::Error::custom)?;
                if (image.width, image.height) != (repr.width, repr.height) {
                    return Err(serde::de::Error::custom(format_args!(
                        "a {}x{} image holds a {}x{} KTX2 container",
                        repr.width, repr.height, image.width, image.height
                    )));
                }
                Ok(image)
            }
            _ => Err(serde::de::Error::custom(
                "an image holds exactly one of `data` and `ktx2`, and `pixels` and `range` \
                 only beside `data`",
            )),
        }
    }
}

/// The largest encoded image (PNG, JPEG, GIF) a reader takes in, file or
/// response body: 256 MiB. A longer one is refused before it is buffered.
pub const MAX_ENCODED_IMAGE_BYTES: u64 = 256 * 1024 * 1024;

/// Why pixel data was rejected by [`Image::try_from_rgba8`] or [`Image::try_from_pixels`].
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ImageDataError {
    /// `width * height` times the bytes a pixel takes doesn't fit in `usize`.
    #[error("{width}x{height} pixels' byte count overflows usize")]
    SizeOverflow {
        /// Requested width in pixels.
        width: u32,
        /// Requested height in pixels.
        height: u32,
    },
    /// The buffer length isn't `width * height` times the bytes a pixel takes.
    #[error("{width}x{height} pixels need {expected} bytes, got {actual}")]
    LengthMismatch {
        /// Requested width in pixels.
        width: u32,
        /// Requested height in pixels.
        height: u32,
        /// `width * height` times [`ImagePixels::bytes_per_pixel`].
        expected: usize,
        /// `data.len()`.
        actual: usize,
    },
    /// A `Rgba16Float` channel is not a finite number, or an alpha lies outside
    /// `0.0..=1.0`.
    #[error("pixel {pixel} holds a channel that is not finite, or an alpha outside 0..=1")]
    ChannelOutOfRange {
        /// The index of the first such pixel, in row-major order.
        pixel: usize,
    },
}

/// `width * height * bytes_per_pixel` in `usize`, or `None` on overflow.
fn pixel_byte_len(width: u32, height: u32, pixels: ImagePixels) -> Option<usize> {
    usize::try_from(width)
        .ok()?
        .checked_mul(usize::try_from(height).ok()?)?
        .checked_mul(pixels.bytes_per_pixel())
}

/// The first of `pixels`, RGBA half floats, whose colour is not finite or whose alpha
/// lies outside `0.0..=1.0`.
#[expect(
    clippy::needless_bitwise_bool,
    reason = "a branch a channel keeps the loop from taking a vector of them"
)]
fn first_out_of_range(pixels: &[[u8; 8]]) -> Option<usize> {
    /// The pixels folded without a branch between two looks at the result.
    const RUN: usize = 1024;
    let out_of_range = |pixel: &[u8; 8]| {
        let [red, green, blue, alpha] =
            [0, 2, 4, 6].map(|at| u16::from_le_bytes([pixel[at], pixel[at + 1]]));
        // Every exponent bit set is an infinity or a NaN; the bits of the half floats
        // from zero to one stand in their order, and negative zero is zero.
        let not_finite = |bits: u16| bits & 0x7C00 == 0x7C00;
        not_finite(red)
            | not_finite(green)
            | not_finite(blue)
            | ((alpha > 0x3C00) & (alpha != 0x8000))
    };
    let run = pixels.chunks(RUN).position(|run| {
        run.iter()
            .fold(false, |any, pixel| any | out_of_range(pixel))
    })?;
    let start = run * RUN;
    pixels[start..]
        .iter()
        .position(out_of_range)
        .map(|at| start + at)
}

impl Default for Image {
    #[inline]
    fn default() -> Self {
        Self {
            width: 0,
            height: 0,
            inner: Arc::new(ImageInner::Pixels {
                data: Vec::new(),
                format: ImagePixels::Rgba8,
                range: ImageRange::Sdr,
            }),
        }
    }
}

impl Image {
    /// Creates a new image from RGBA8 pixel data.
    ///
    /// # Arguments
    ///
    /// * `width` - The width of the image in pixels
    /// * `height` - The height of the image in pixels
    /// * `data` - The pixel data in RGBA8 format (4 bytes per pixel)
    ///
    /// # Panics
    ///
    /// Panics if `width * height * 4` overflows `usize` or doesn't equal
    /// `data.len()`. Use [`try_from_rgba8`](Self::try_from_rgba8) when the
    /// dimensions or the buffer come from outside the program (a decoder, a
    /// file, the network).
    #[must_use]
    #[inline]
    #[expect(
        clippy::panic,
        reason = "the documented `# Panics` contract; `try_from_rgba8` is the fallible form"
    )]
    pub fn from_rgba8(width: u32, height: u32, data: Vec<u8>) -> Self {
        match Self::try_from_rgba8(width, height, data) {
            Ok(image) => image,
            Err(error) => panic!("Image::from_rgba8: {error}; use Image::try_from_rgba8"),
        }
    }

    /// Creates a new image from RGBA8 pixel data, rejecting a buffer whose
    /// length isn't `width * height * 4`.
    ///
    /// The expected length is computed in `usize` with checked arithmetic, so
    /// dimensions whose byte count overflows are rejected rather than wrapped
    /// into a length a short buffer could match.
    ///
    /// # Errors
    ///
    /// [`ImageDataError::SizeOverflow`] if `width * height * 4` doesn't fit in
    /// `usize`; [`ImageDataError::LengthMismatch`] if it does but differs from
    /// `data.len()`.
    pub fn try_from_rgba8(width: u32, height: u32, data: Vec<u8>) -> Result<Self, ImageDataError> {
        Self::try_from_pixels(width, height, data, ImagePixels::Rgba8)
    }

    /// Creates an image of `pixels` stored as `data` in the working encoding
    /// (extended-range sRGB, straight alpha, ADR-0470 §3). A decode wider than sRGB
    /// builds its `Rgba16Float` image here, and so can an image provider.
    ///
    /// ```
    /// use flui_painting::paint::{Image, ImagePixels};
    ///
    /// // One pixel of extended-range red (1.25, -0.25, 0.0) at full alpha, as half floats.
    /// let bits: [u16; 4] = [0x3D00, 0xB400, 0x0000, 0x3C00];
    /// let data: Vec<u8> = bits.iter().flat_map(|channel| channel.to_le_bytes()).collect();
    /// let image = Image::try_from_pixels(1, 1, data, ImagePixels::Rgba16Float)
    ///     .expect("eight bytes of finite channels");
    /// assert_eq!(image.pixels(), ImagePixels::Rgba16Float);
    /// ```
    ///
    /// # Errors
    ///
    /// [`ImageDataError::SizeOverflow`] if `width * height` times the bytes a pixel
    /// takes doesn't fit in `usize`; [`ImageDataError::LengthMismatch`] if it does but
    /// differs from `data.len()`; [`ImageDataError::ChannelOutOfRange`] for a
    /// `Rgba16Float` channel that is not finite or an alpha outside `0.0..=1.0`.
    pub fn try_from_pixels(
        width: u32,
        height: u32,
        data: Vec<u8>,
        pixels: ImagePixels,
    ) -> Result<Self, ImageDataError> {
        let expected = pixel_byte_len(width, height, pixels)
            .ok_or(ImageDataError::SizeOverflow { width, height })?;
        if data.len() != expected {
            return Err(ImageDataError::LengthMismatch {
                width,
                height,
                expected,
                actual: data.len(),
            });
        }
        if pixels == ImagePixels::Rgba16Float
            && let Some(pixel) = first_out_of_range(data.as_chunks::<8>().0)
        {
            return Err(ImageDataError::ChannelOutOfRange { pixel });
        }
        Ok(Self {
            width,
            height,
            inner: Arc::new(ImageInner::Pixels {
                data,
                format: pixels,
                range: ImageRange::Sdr,
            }),
        })
    }

    /// This image's pixels read as `range` (ADR-0477): a decode of an HDR image or
    /// a gain-mapped one builds its image here, and so can an image provider.
    ///
    /// The result is a new image, whose identity ([`data_ptr`](Self::data_ptr))
    /// differs from this one's, even when this was the only handle; the pixels move
    /// into it when no other handle shares them, and are copied otherwise.
    ///
    /// ```
    /// use flui_painting::paint::{
    ///     GainMap, GainMapChannels, GainMapMetadata, GainMapPixels, Image, ImageRange,
    /// };
    /// use flui_painting::styling::Color;
    ///
    /// let map = GainMapPixels::try_new(1, 1, GainMapChannels::One, vec![255])
    ///     .expect("one sample");
    /// let gain_map = GainMap::try_new(map, GainMapMetadata::new(0.0, 1.0))
    ///     .expect("metadata in range");
    /// let image = Image::solid_color(2, 2, Color::WHITE)
    ///     .try_with_range(ImageRange::GainMapped(gain_map))
    ///     .expect("the map is no larger than its base");
    /// assert!(matches!(image.range(), ImageRange::GainMapped(_)));
    /// ```
    ///
    /// # Errors
    ///
    /// [`InvalidGainMap::LargerThanBase`] for a gain map wider or taller than this
    /// image; [`InvalidGainMap::NotPixels`] for an image that holds a `KTX 2.0`
    /// container, whose blocks carry no range.
    pub fn try_with_range(self, range: ImageRange) -> Result<Self, InvalidGainMap> {
        self.fits_range(&range)?;
        Ok(self.with_fitting_range(range))
    }

    /// Why `range` cannot describe this image: the image is a `KTX 2.0`
    /// container, or `range` holds a gain map wider or taller than it.
    pub(super) fn fits_range(&self, range: &ImageRange) -> Result<(), InvalidGainMap> {
        if let ImageInner::Ktx2(_) = &*self.inner {
            return Err(InvalidGainMap::NotPixels);
        }
        if let ImageRange::GainMapped(gain_map) = range {
            let map = gain_map.pixels();
            if map.width() > self.width || map.height() > self.height {
                return Err(InvalidGainMap::LargerThanBase {
                    map_width: map.width(),
                    map_height: map.height(),
                    width: self.width,
                    height: self.height,
                });
            }
        }
        Ok(())
    }

    /// [`try_with_range`](Self::try_with_range) for a `range` that
    /// [`fits_range`](Self::fits_range) accepted; a `KTX 2.0` image, which it
    /// refuses, comes back as it is.
    pub(super) fn with_fitting_range(self, range: ImageRange) -> Self {
        let mut source = self.inner;
        let (data, format) = match Arc::get_mut(&mut source) {
            Some(ImageInner::Pixels { data, format, .. }) => (mem::take(data), *format),
            _ => match &*source {
                ImageInner::Pixels { data, format, .. } => (data.clone(), *format),
                ImageInner::Ktx2(_) => {
                    return Self {
                        width: self.width,
                        height: self.height,
                        inner: source,
                    };
                }
            },
        };
        // The new allocation is made while the source's is still held, so the
        // allocator cannot hand the freed block back and `data_ptr` names a new
        // identity even when the pixels moved.
        let inner = Arc::new(ImageInner::Pixels {
            data,
            format,
            range,
        });
        drop(source);
        Self {
            width: self.width,
            height: self.height,
            inner,
        }
    }

    /// What the pixels mean above SDR white (ADR-0477): [`ImageRange::Sdr`] unless a
    /// decode or [`try_with_range`](Self::try_with_range) made the image HDR or gave
    /// it a gain map, and always for a `KTX 2.0` image.
    /// [`ImageContent::Pixels`] holds the base's pixels either way.
    #[inline]
    #[must_use]
    pub fn range(&self) -> &ImageRange {
        match &*self.inner {
            ImageInner::Pixels { range, .. } => range,
            ImageInner::Ktx2(_) => &SDR_RANGE,
        }
    }

    /// The bytes this image holds: its pixels and, for a gain-mapped image, its
    /// map's samples, or a `KTX 2.0` image's blocks of every level. What a cache of
    /// decoded images charges for it.
    ///
    /// ```
    /// use flui_painting::paint::{
    ///     GainMap, GainMapChannels, GainMapMetadata, GainMapPixels, Image, ImageRange,
    /// };
    /// use flui_painting::styling::Color;
    ///
    /// let map = GainMapPixels::try_new(1, 1, GainMapChannels::Three, vec![255; 4])
    ///     .expect("one sample");
    /// let gain_map = GainMap::try_new(map, GainMapMetadata::new(0.0, 1.0))
    ///     .expect("metadata in range");
    /// let image = Image::solid_color(2, 2, Color::WHITE);
    /// assert_eq!(image.held_bytes(), 16);
    /// let image = image
    ///     .try_with_range(ImageRange::GainMapped(gain_map))
    ///     .expect("the map is no larger than its base");
    /// assert_eq!(image.held_bytes(), 20);
    /// ```
    #[must_use]
    pub fn held_bytes(&self) -> usize {
        match &*self.inner {
            ImageInner::Pixels { data, range, .. } => {
                let map = match range {
                    ImageRange::GainMapped(gain_map) => gain_map.pixels().data().len(),
                    ImageRange::Sdr | ImageRange::Hdr => 0,
                };
                data.len().saturating_add(map)
            }
            ImageInner::Ktx2(ktx2) => ktx2
                .levels()
                .iter()
                .map(|level| level.bytes().len())
                .fold(0, usize::saturating_add),
        }
    }

    /// Creates an [`Image`] that holds a parsed [`Ktx2Image`] (`BCn`, `ETC2`,
    /// `ASTC 4x4`, or uncompressed `RGBA8`, with the levels it carries).
    ///
    /// Nothing is decoded here: the image holds the blocks alone
    /// ([`ImageContent::Ktx2`]). The engine uploads them as they are where the
    /// device has their format, and decodes each level for the upload where
    /// it has not (ADR-0474). The image draws the levels it carries and no
    /// others: unlike a decoded image, it gets no chain at
    /// [`FilterQuality::Medium`](crate::paint::FilterQuality::Medium).
    #[must_use]
    pub fn from_ktx2(ktx2: Ktx2Image) -> Self {
        Self {
            width: ktx2.width(),
            height: ktx2.height(),
            inner: Arc::new(ImageInner::Ktx2(ktx2)),
        }
    }

    /// Parses a `KTX 2.0` container and wraps it in an [`Image`].
    ///
    /// # Errors
    /// Returns [`Ktx2Error`] when `bytes` is not a valid `KTX 2.0` 2D image.
    pub fn from_ktx2_bytes(bytes: &[u8]) -> Result<Self, Ktx2Error> {
        Ok(Self::from_ktx2(Ktx2Image::parse(bytes)?))
    }

    /// What the image holds: decoded pixels, or the blocks of a `KTX 2.0`
    /// container that decode only where a reader asks for them.
    #[inline]
    #[must_use]
    pub fn content(&self) -> ImageContent<'_> {
        match &*self.inner {
            ImageInner::Pixels { data, .. } => ImageContent::Pixels { bytes: data },
            ImageInner::Ktx2(ktx2) => ImageContent::Ktx2(ktx2),
        }
    }

    /// The pixels as RGBA8 inside sRGB, for what shows eight bits a channel (a window's
    /// icon): an [`ImagePixels::Rgba8`] image's own bytes, and an image wider than sRGB with
    /// each channel clamped to it. `None` for an [`ImageRange::Hdr`] image, whose light needs
    /// a tone map rather than a clamp, and for `KTX 2.0` blocks.
    ///
    /// ```
    /// use flui_painting::paint::{Image, ImagePixels};
    ///
    /// // Red (1.25, -0.25, 0.0), past sRGB, as half floats.
    /// let bits: [u16; 4] = [0x3D00, 0xB400, 0x0000, 0x3C00];
    /// let wide: Vec<u8> = bits.iter().flat_map(|channel| channel.to_le_bytes()).collect();
    /// let image = Image::try_from_pixels(1, 1, wide, ImagePixels::Rgba16Float)
    ///     .expect("eight bytes of finite channels");
    /// assert_eq!(image.srgb8_pixels().as_deref(), Some(&[255, 0, 0, 255][..]));
    /// ```
    #[must_use]
    pub fn srgb8_pixels(&self) -> Option<Cow<'_, [u8]>> {
        let ImageInner::Pixels {
            data,
            format,
            range,
        } = &*self.inner
        else {
            return None;
        };
        if matches!(range, ImageRange::Hdr) {
            return None;
        }
        Some(match format {
            ImagePixels::Rgba8 => Cow::Borrowed(data),
            ImagePixels::Rgba16Float => data
                .as_chunks::<2>()
                .0
                .iter()
                .map(|bits| {
                    let channel = flui_foundation::half_float::decode(u16::from_le_bytes(*bits));
                    // A float cast to an integer saturates, which is the clamp.
                    (channel * 255.0).round() as u8
                })
                .collect(),
        })
    }

    /// Returns the width of the image in pixels.
    #[inline]
    #[must_use]
    pub const fn width(&self) -> u32 {
        self.width
    }

    /// Returns the height of the image in pixels.
    #[inline]
    #[must_use]
    pub const fn height(&self) -> u32 {
        self.height
    }

    /// Returns the size of the image.
    #[inline]
    #[must_use]
    pub fn size(&self) -> Size<f64> {
        Size::new(f64::from(self.width), f64::from(self.height))
    }

    /// The format of the image's pixels: those [`ImageContent::Pixels`] holds,
    /// [`ImagePixels::Rgba8`] for an image inside sRGB and
    /// [`ImagePixels::Rgba16Float`] for a decode wider than it (ADR-0470 §3); a
    /// `KTX 2.0` image's levels decode to [`ImagePixels::Rgba8`].
    #[inline]
    #[must_use]
    pub fn pixels(&self) -> ImagePixels {
        match &*self.inner {
            ImageInner::Pixels { format, .. } => *format,
            ImageInner::Ktx2(_) => ImagePixels::Rgba8,
        }
    }

    /// The alpha of the pixel at `x` and `y`, or `None` past the image's sides and for `KTX 2.0` blocks.
    pub(crate) fn alpha_at(&self, x: u32, y: u32) -> Option<f32> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let ImageInner::Pixels { data, format, .. } = &*self.inner else {
            return None;
        };
        let pixel = (y as usize * self.width as usize + x as usize) * format.bytes_per_pixel();
        match format {
            ImagePixels::Rgba8 => data.get(pixel + 3).map(|alpha| f32::from(*alpha) / 255.0),
            ImagePixels::Rgba16Float => {
                let bits = data.get(pixel + 6..)?.first_chunk::<2>()?;
                Some(flui_foundation::half_float::decode(u16::from_le_bytes(
                    *bits,
                )))
            }
        }
    }

    /// Returns a stable pointer-based identity for this image.
    ///
    /// Images that share the same underlying `Arc` (i.e., cloned handles)
    /// return the same value. This is O(1) and suitable for use as a cache
    /// key to avoid re-hashing large pixel buffers every frame.
    #[inline]
    #[must_use]
    pub fn data_ptr(&self) -> usize {
        Arc::as_ptr(&self.inner) as usize
    }

    /// Creates a clone of the image that shares the underlying data.
    ///
    /// This is a cheap operation because the data is reference-counted.
    #[inline]
    #[must_use]
    pub fn clone_handle(&self) -> Self {
        self.clone()
    }

    /// Creates a solid color image, rejecting dimensions whose RGBA8 byte
    /// length overflows `usize`.
    ///
    /// # Errors
    ///
    /// [`ImageDataError::SizeOverflow`] if `width * height * 4` does not fit
    /// in `usize`.
    #[inline]
    pub fn try_solid_color(width: u32, height: u32, color: Color) -> Result<Self, ImageDataError> {
        let byte_len = pixel_byte_len(width, height, ImagePixels::Rgba8)
            .ok_or(ImageDataError::SizeOverflow { width, height })?;
        let pixel = color.to_rgba8();
        let data: Vec<u8> = pixel.iter().copied().cycle().take(byte_len).collect();

        Self::try_from_rgba8(width, height, data)
    }

    /// Creates a solid color image.
    ///
    /// Useful for placeholders, backgrounds, and testing.
    ///
    /// # Panics
    ///
    /// Panics if `width * height * 4` overflows `usize`. Use
    /// [`try_solid_color`](Self::try_solid_color) when the dimensions come from
    /// outside the program.
    ///
    /// # Examples
    ///
    /// ```
    /// use flui_painting::{styling::Color, paint::Image};
    ///
    /// // Red 100x100 image
    /// let image = Image::solid_color(100, 100, Color::RED);
    /// assert_eq!(image.width(), 100);
    /// assert_eq!(image.height(), 100);
    /// ```
    #[must_use]
    #[inline]
    #[expect(
        clippy::panic,
        reason = "the documented `# Panics` contract; `try_solid_color` is the fallible form"
    )]
    pub fn solid_color(width: u32, height: u32, color: Color) -> Self {
        match Self::try_solid_color(width, height, color) {
            Ok(image) => image,
            Err(error) => panic!("Image::solid_color: {error}; use Image::try_solid_color"),
        }
    }

    /// Creates a fully transparent image.
    ///
    /// Useful for creating empty image buffers or placeholders.
    ///
    /// # Panics
    ///
    /// Panics if `width * height * 4` overflows `usize`, as
    /// [`solid_color`](Self::solid_color) does. Use
    /// [`try_solid_color`](Self::try_solid_color) with
    /// [`Color::TRANSPARENT`] when the dimensions come from outside the program.
    ///
    /// # Examples
    ///
    /// ```
    /// use flui_painting::paint::Image;
    ///
    /// let image = Image::transparent(200, 150);
    /// assert_eq!(image.width(), 200);
    /// assert_eq!(image.height(), 150);
    /// ```
    #[must_use]
    #[inline]
    pub fn transparent(width: u32, height: u32) -> Self {
        Self::solid_color(width, height, Color::TRANSPARENT)
    }

    /// Returns the aspect ratio (width / height) of the image.
    ///
    /// Returns 0.0 if height is 0.
    ///
    /// # Examples
    ///
    /// ```
    /// use flui_painting::{styling::Color, paint::Image};
    ///
    /// let image = Image::solid_color(1920, 1080, Color::BLACK);
    /// assert!((image.aspect_ratio() - 16.0 / 9.0).abs() < 0.01);
    /// ```
    #[inline]
    #[must_use]
    pub fn aspect_ratio(&self) -> f64 {
        if self.height == 0 {
            0.0
        } else {
            self.width as f64 / self.height as f64
        }
    }
}

impl PartialEq for Image {
    /// Images are equal if they have the same dimensions and point to the same
    /// data.
    ///
    /// Note: This uses Arc pointer equality, not pixel-by-pixel comparison.
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        self.width == other.width
            && self.height == other.height
            && Arc::ptr_eq(&self.inner, &other.inner)
    }
}

/// How to repeat an image to fill its layout bounds.
///
/// # Examples
///
/// ```
/// use flui_painting::paint::ImageRepeat;
///
/// let repeat = ImageRepeat::RepeatX;
/// assert_eq!(repeat, ImageRepeat::RepeatX);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[derive(flui_foundation::inspect::Inspect)]
#[non_exhaustive]
pub enum ImageRepeat {
    /// Repeat the image in both the x and y directions until the box is filled.
    Repeat,

    /// Repeat the image in the x direction until the box is filled
    /// horizontally.
    RepeatX,

    /// Repeat the image in the y direction until the box is filled vertically.
    RepeatY,

    /// Do not repeat the image.
    #[default]
    NoRepeat,
}

/// A color filter applied to an image or a layer.
///
/// # Examples
///
/// ```
/// use flui_painting::{paint::{BlendMode, ColorFilter}, styling::Color};
///
/// let filter = ColorFilter::mode(Color::RED, BlendMode::Multiply);
/// ```
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[expect(
    clippy::exhaustive_enums,
    reason = "every backend lowers each filter, and a `_` arm would draw a new one unfiltered"
)]
pub enum ColorFilter {
    /// Apply a Porter-Duff / W3C blend of a solid color over each pixel.
    Mode {
        /// The solid filter color (SRC).
        color: Color,
        /// The blend equation to apply.
        blend_mode: BlendMode,
    },

    /// Apply a 5×4 row-major matrix transformation in un-premultiplied RGBA.
    ///
    /// The matrix is applied as follows:
    /// ```text
    /// | R' |   | a00 a01 a02 a03 a04 |   | R |
    /// | G' |   | a10 a11 a12 a13 a14 |   | G |
    /// | B' | = | a20 a21 a22 a23 a24 | * | B |
    /// | A' |   | a30 a31 a32 a33 a34 |   | A |
    /// | 1  |   |  0   0   0   0   1  |   | 1 |
    /// ```
    ///
    /// All channels are clamped to `[0, 1]` after multiplication.
    Matrix(ColorMatrix),

    /// Apply [`Mode`](Self::Mode), then [`Matrix`](Self::Matrix) to its
    /// result, in one pass.
    ///
    /// A blend of a colour in most modes followed by a matrix is not one
    /// matrix. An image tinted and then inverted is this filter with
    /// [`ColorMatrix::invert`], the order Flutter 3.50.4's Impeller applies a
    /// paint's `colorFilter` and its `invertColors` in
    /// (`impeller/display_list/paint.cc`, `WrapWithInvertColors` around
    /// `WrapWithGPUColorFilter`).
    ModeThenMatrix {
        /// The solid filter color (SRC) of the first step.
        color: Color,
        /// The blend equation of the first step.
        blend_mode: BlendMode,
        /// The matrix applied to the blended pixel, in un-premultiplied RGBA.
        matrix: ColorMatrix,
    },

    /// Apply the IEC 61966-2-1 transfer: linear light → sRGB-encoded.
    ///
    /// RGB channels are gamma-encoded per channel; alpha is passed through
    /// unchanged.
    LinearToSrgbGamma,

    /// Apply the IEC 61966-2-1 inverse transfer: sRGB-encoded → linear light.
    ///
    /// RGB channels are gamma-decoded per channel; alpha is passed through
    /// unchanged.
    SrgbToLinearGamma,
}

/// Whether a source blended with `mode` over a transparent destination keeps
/// a non-zero source factor, so an opaque source stays visible there: the
/// dual of [`BlendMode::keeps_destination_under_transparent_source`].
const fn source_reaches_a_transparent_destination(mode: BlendMode) -> bool {
    match mode {
        BlendMode::Clear
        | BlendMode::Dst
        | BlendMode::SrcIn
        | BlendMode::DstIn
        | BlendMode::DstOut
        | BlendMode::SrcAtop
        | BlendMode::Modulate => false,
        BlendMode::Src
        | BlendMode::SrcOver
        | BlendMode::DstOver
        | BlendMode::SrcOut
        | BlendMode::DstAtop
        | BlendMode::Xor
        | BlendMode::Plus
        | BlendMode::Screen
        | BlendMode::Overlay
        | BlendMode::Darken
        | BlendMode::Lighten
        | BlendMode::ColorDodge
        | BlendMode::ColorBurn
        | BlendMode::HardLight
        | BlendMode::SoftLight
        | BlendMode::Difference
        | BlendMode::Exclusion
        | BlendMode::Multiply
        | BlendMode::Hue
        | BlendMode::Saturation
        | BlendMode::Color
        | BlendMode::Luminosity => true,
    }
}

impl ColorFilter {
    /// Whether the filter turns a transparent black pixel into a visible
    /// one, so a layer it filters changes pixels its children never inked.
    ///
    /// A `Mode` filter blends its colour (the source) over the pixel (the
    /// destination): over a transparent destination only the source factor
    /// counts, which is zero for `Clear`, `Dst`, `SrcIn`, `DstIn`, `DstOut`,
    /// `SrcAtop` and `Modulate`, and one or more for every other mode. A
    /// `Matrix` maps transparent black to its offset column, visible when
    /// the alpha offset is positive. The gamma transfers pass alpha through.
    /// A `ModeThenMatrix` does when its blend does or its matrix does: a
    /// blend that leaves transparent black hands the matrix transparent
    /// black, and one that colours it is counted as visible whatever the
    /// matrix then makes of it.
    #[must_use]
    pub fn modifies_transparent_black(&self) -> bool {
        match self {
            ColorFilter::Mode { color, blend_mode } => {
                !color.is_transparent() && source_reaches_a_transparent_destination(*blend_mode)
            }
            ColorFilter::Matrix(matrix) => matrix.modifies_transparent_black(),
            ColorFilter::ModeThenMatrix {
                color,
                blend_mode,
                matrix,
            } => {
                ColorFilter::mode(*color, *blend_mode).modifies_transparent_black()
                    || matrix.modifies_transparent_black()
            }
            ColorFilter::LinearToSrgbGamma | ColorFilter::SrgbToLinearGamma => false,
        }
    }

    /// Whether the filter leaves every pixel as it was, so that a renderer draws the content it
    /// filters with no group.
    ///
    /// The identity matrix does, and so does a `Mode` filter of a transparent colour under a mode
    /// that keeps what a transparent source covers, or of any colour under `Dst`. A
    /// `ModeThenMatrix` does when both its steps do. The gamma transfers never do.
    #[must_use]
    pub fn is_identity(&self) -> bool {
        match self {
            ColorFilter::Mode { color, blend_mode } => {
                *blend_mode == BlendMode::Dst
                    || (color.is_transparent()
                        && blend_mode.keeps_destination_under_transparent_source())
            }
            ColorFilter::Matrix(matrix) => *matrix == ColorMatrix::identity(),
            ColorFilter::ModeThenMatrix {
                color,
                blend_mode,
                matrix,
            } => {
                ColorFilter::mode(*color, *blend_mode).is_identity()
                    && *matrix == ColorMatrix::identity()
            }
            ColorFilter::LinearToSrgbGamma | ColorFilter::SrgbToLinearGamma => false,
        }
    }

    /// Creates a color filter that applies a color blend mode.
    #[inline]
    #[must_use]
    pub const fn mode(color: Color, blend_mode: BlendMode) -> Self {
        ColorFilter::Mode { color, blend_mode }
    }

    /// Creates a color filter that applies a 5×4 matrix transformation.
    ///
    /// The rows are R, G, B and A, each four multipliers and an offset.
    #[inline]
    #[must_use]
    pub const fn matrix(matrix: ColorMatrix) -> Self {
        ColorFilter::Matrix(matrix)
    }

    /// Creates a color filter that blends `color` by `blend_mode`, then
    /// applies `matrix` to the result.
    #[inline]
    #[must_use]
    pub const fn mode_then_matrix(
        color: Color,
        blend_mode: BlendMode,
        matrix: ColorMatrix,
    ) -> Self {
        ColorFilter::ModeThenMatrix {
            color,
            blend_mode,
            matrix,
        }
    }

    /// Creates a color filter that converts from linear to sRGB gamma.
    #[inline]
    #[must_use]
    pub const fn linear_to_srgb_gamma() -> Self {
        ColorFilter::LinearToSrgbGamma
    }

    /// Creates a color filter that converts from sRGB to linear gamma.
    #[inline]
    #[must_use]
    pub const fn srgb_to_linear_gamma() -> Self {
        ColorFilter::SrgbToLinearGamma
    }

    /// Creates a grayscale color filter using luminance.
    #[inline]
    #[must_use]
    pub const fn grayscale() -> Self {
        ColorFilter::Matrix(ColorMatrix::new([
            0.2126, 0.7152, 0.0722, 0.0, 0.0, // R = luminance
            0.2126, 0.7152, 0.0722, 0.0, 0.0, // G = luminance
            0.2126, 0.7152, 0.0722, 0.0, 0.0, // B = luminance
            0.0, 0.0, 0.0, 1.0, 0.0, // A = unchanged
        ]))
    }

    /// Creates a sepia tone color filter.
    #[inline]
    #[must_use]
    pub const fn sepia() -> Self {
        ColorFilter::Matrix(ColorMatrix::new([
            0.393, 0.769, 0.189, 0.0, 0.0, 0.349, 0.686, 0.168, 0.0, 0.0, 0.272, 0.534, 0.131, 0.0,
            0.0, 0.0, 0.0, 0.0, 1.0, 0.0,
        ]))
    }

    /// Creates an inverted color filter.
    ///
    /// Matrix channels are normalized to `0..=1` (the engine divides by 255
    /// before applying), so the offset that turns `-c` into `1 - c` is 1.
    #[inline]
    #[must_use]
    pub const fn invert() -> Self {
        ColorFilter::Matrix(ColorMatrix::new([
            -1.0, 0.0, 0.0, 0.0, 1.0, 0.0, -1.0, 0.0, 0.0, 1.0, 0.0, 0.0, -1.0, 0.0, 1.0, 0.0, 0.0,
            0.0, 1.0, 0.0,
        ]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn try_solid_color_rejects_overflowing_dimensions() {
        assert_eq!(
            Image::try_solid_color(u32::MAX, u32::MAX, Color::RED),
            Err(ImageDataError::SizeOverflow {
                width: u32::MAX,
                height: u32::MAX,
            })
        );
    }

    #[test]
    #[should_panic(expected = "Image::solid_color:")]
    fn solid_color_panics_on_overflowing_dimensions() {
        let _ = Image::solid_color(u32::MAX, u32::MAX, Color::RED);
    }
}
