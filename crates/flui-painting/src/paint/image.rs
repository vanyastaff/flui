//! Image handling types for painting.

use std::sync::Arc;

use crate::{
    paint::{
        BlendMode,
        effects::ColorMatrix,
        ktx2::{Ktx2Error, Ktx2Image},
    },
    styling::Color,
};
use flui_foundation::geometry::Size;

/// What an [`Image`]'s allocation holds: one form or the other, never both
/// (ADR-0474).
#[derive(Debug)]
enum ImageInner {
    /// RGBA8 pixels, `width * height * 4` bytes.
    Pixels(Vec<u8>),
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
    /// RGBA8 pixels, row-major, four bytes a pixel.
    #[non_exhaustive]
    Pixels {
        /// `width * height * 4` bytes.
        bytes: &'a [u8],
    },
    /// The blocks and levels of a `KTX 2.0` container. A reader that needs
    /// pixels decodes the levels it reads with
    /// [`Ktx2Image::decode_level_rgba8`] and keeps them no longer than it reads them.
    Ktx2(&'a Ktx2Image),
}

impl<'a> ImageContent<'a> {
    /// The pixel bytes, or `None` for `KTX 2.0` blocks.
    #[inline]
    #[must_use]
    pub const fn pixel_bytes(self) -> Option<&'a [u8]> {
        match self {
            Self::Pixels { bytes } => Some(bytes),
            Self::Ktx2(_) => None,
        }
    }
}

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

/// An image serializes as its size and either its RGBA8 pixels (`data`) or
/// its `KTX 2.0` container (`ktx2`), written without supercompression.
#[cfg(feature = "serde")]
impl serde::Serialize for Image {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let mut s = serializer.serialize_struct("Image", 3)?;
        s.serialize_field("width", &self.width)?;
        s.serialize_field("height", &self.height)?;
        match &*self.inner {
            ImageInner::Pixels(bytes) => s.serialize_field("data", bytes)?,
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
            data: Option<Vec<u8>>,
            #[serde(default)]
            ktx2: Option<Vec<u8>>,
        }

        let repr = <ImageRepr as serde::Deserialize>::deserialize(deserializer)?;
        match (repr.data, repr.ktx2) {
            (Some(data), None) => Self::try_from_rgba8(repr.width, repr.height, data)
                .map_err(serde::de::Error::custom),
            (None, Some(container)) => {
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
                "an image holds exactly one of `data` and `ktx2`",
            )),
        }
    }
}

/// The largest encoded image (PNG, JPEG, GIF) a reader takes in, file or
/// response body: 256 MiB. A longer one is refused before it is buffered.
pub const MAX_ENCODED_IMAGE_BYTES: u64 = 256 * 1024 * 1024;

/// Why RGBA8 pixel data was rejected by [`Image::try_from_rgba8`].
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ImageDataError {
    /// `width * height * 4` doesn't fit in `usize`.
    #[error("{width}x{height} RGBA8 byte count overflows usize")]
    SizeOverflow {
        /// Requested width in pixels.
        width: u32,
        /// Requested height in pixels.
        height: u32,
    },
    /// The buffer length isn't `width * height * 4`.
    #[error("{width}x{height} RGBA8 needs {expected} bytes, got {actual}")]
    LengthMismatch {
        /// Requested width in pixels.
        width: u32,
        /// Requested height in pixels.
        height: u32,
        /// `width * height * 4`.
        expected: usize,
        /// `data.len()`.
        actual: usize,
    },
}

/// `width * height * 4` in `usize`, or `None` on overflow.
fn rgba8_byte_len(width: u32, height: u32) -> Option<usize> {
    usize::try_from(width)
        .ok()?
        .checked_mul(usize::try_from(height).ok()?)?
        .checked_mul(4)
}

impl Default for Image {
    #[inline]
    fn default() -> Self {
        Self {
            width: 0,
            height: 0,
            inner: Arc::new(ImageInner::Pixels(Vec::new())),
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
            Err(error) => panic!("Image::from_rgba8: {error}"),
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
        let expected =
            rgba8_byte_len(width, height).ok_or(ImageDataError::SizeOverflow { width, height })?;
        if data.len() != expected {
            return Err(ImageDataError::LengthMismatch {
                width,
                height,
                expected,
                actual: data.len(),
            });
        }
        Ok(Self {
            width,
            height,
            inner: Arc::new(ImageInner::Pixels(data)),
        })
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

    /// What the image holds: RGBA8 pixels, or the blocks of a `KTX 2.0`
    /// container that decode only where a reader asks for them.
    #[inline]
    #[must_use]
    pub fn content(&self) -> ImageContent<'_> {
        match &*self.inner {
            ImageInner::Pixels(bytes) => ImageContent::Pixels { bytes },
            ImageInner::Ktx2(ktx2) => ImageContent::Ktx2(ktx2),
        }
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
        let byte_len =
            rgba8_byte_len(width, height).ok_or(ImageDataError::SizeOverflow { width, height })?;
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
            Err(error) => panic!("Image::solid_color: {error}"),
        }
    }

    /// Creates a fully transparent image.
    ///
    /// Useful for creating empty image buffers or placeholders.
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
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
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
    #[must_use]
    pub fn modifies_transparent_black(&self) -> bool {
        match self {
            ColorFilter::Mode { color, blend_mode } => {
                !color.is_transparent() && source_reaches_a_transparent_destination(*blend_mode)
            }
            ColorFilter::Matrix(matrix) => matrix.modifies_transparent_black(),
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
    /// The `matrix` argument is the row-major `[f32; 20]` array (rows R/G/B/A,
    /// each row has 4 multipliers then an additive offset).  Internally the
    /// array is wrapped in [`ColorMatrix`] to keep the IR uniform.
    #[inline]
    #[must_use]
    pub const fn matrix(matrix: [f32; 20]) -> Self {
        ColorFilter::Matrix(ColorMatrix::new(matrix))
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
