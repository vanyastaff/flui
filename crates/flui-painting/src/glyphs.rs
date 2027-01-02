//! The raster side of text (ADR-0416 §5): the key that names one glyph
//! bitmap, the registry that keeps the faces keys name alive, the rasterizer
//! that draws them, and what an atlas reads off a paragraph.
//!
//! The engine draws text from these types and a
//! [`ShapedParagraph`](crate::display_list::ShapedParagraph), and nothing
//! else: no shaper type crosses. A [`GlyphKey`] names its face by font blob
//! id and face index, never by a process table; a [`FontRegistry`] holds the
//! blob for as long as a key may name it.
//!
//! - `key` - [`GlyphKey`] and its parts.
//! - `registry` - [`FontRegistry`]: faces and interned variation instances.
//! - `color_glyph` - [`ColorImage`]: what a key of a colour glyph rasterizes
//!   to and where its image lies, found without rasterizing it.
//! - `rasterizer` - [`FontRasterizer`], unified `skrifa` scaler for outlines,
//!   `COLRv0`/`COLRv1` paint graphs, `SVG ` glyphs, embedded bitmap strikes,
//!   and `MSDF` fields.
//! - `outline_span` - `OutlineSpans`: how wide a glyph is inside a band, for the
//!   lines of a decoration that leave its tail free (ADR-0552).
//! - `svg` - the bounded subset interpreter that reads an `SVG ` glyph into
//!   the colour-glyph canvas (ADR-0476).
//!
//! Everything here is owned and used through `&mut`: no `static`, no lock.

mod bitmap;
mod color_glyph;
mod colr;
mod drawn;
mod host_glyphs;
mod key;
mod msdf;
mod outline_span;
mod rasterizer;
mod registry;
mod svg;

pub use crate::error::RegisterFaceError;
pub use color_glyph::ColorImage;
pub use host_glyphs::{HostGlyph, HostGlyphMetrics, HostGlyphStyle, HostGlyphs};
pub use key::{FaceKey, GlyphKey, SubpixelBin, Synthesis, VariationId};
pub(crate) use outline_span::OutlineSpans;
pub use rasterizer::FontRasterizer;
pub use registry::{FontBytes, FontRegistry, RunKey};

/// One glyph of a paragraph, placed in device pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct PlacedGlyph {
    /// What to rasterise.
    pub key: GlyphKey,
    /// The device column of the glyph's raster origin; the bitmap's `left`
    /// bearing is added to it.
    pub x: i32,
    /// The device row of the glyph's baseline; the bitmap's `top` bearing is
    /// subtracted from it.
    pub y: i32,
}

const _: () = assert!(std::mem::size_of::<PlacedGlyph>() == 48);

/// How a [`GlyphImage`]'s texels are to be read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a glyph is a coverage mask, a colour image, or an MSDF distance field"
)]
pub enum GlyphContent {
    /// One byte per texel: coverage, to be tinted by the glyph's colour.
    Mask,
    /// Four bytes per texel: the coverage of the left, middle and right third
    /// of the pixel in red, green and blue, each of a box a pixel wide about
    /// it, for an LCD panel of vertical stripes; alpha is zero. Green is the
    /// [`Self::Mask`] of the same glyph (ADR-0528 §1).
    Subpixel,
    /// Four bytes per texel: straight-alpha RGBA in the paragraph's colour
    /// space (an emoji, a colour bitmap face, a `COLRv0`/`COLRv1` glyph or an
    /// `SVG ` glyph), drawn as-is.
    Color,
    /// Four bytes per texel: 3-channel edge-coloured signed distance field in
    /// RGB plus true signed distance in alpha, normalized over
    /// `[-Self::MSDF_PX_RANGE / 2, +Self::MSDF_PX_RANGE / 2]` texels of the
    /// canonical size around `0.5`.
    ///
    /// The texels are those of a font size [`FieldFineness::texels`] times
    /// [`Self::MSDF_CANONICAL_SIZE`], and so are the image's bearings.
    Msdf(FieldFineness),
}

/// How much finer a glyph's distance field is than one of
/// [`GlyphContent::MSDF_CANONICAL_SIZE`]: a letter of thin strokes takes a
/// finer one, or it would be drawn off its outline (ADR-0620).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a renderer scales each field by how fine it is"
)]
pub enum FieldFineness {
    /// The canonical size.
    #[default]
    Once,
    /// Two texels for each one, along each axis.
    Twice,
    /// Four texels for each one, along each axis.
    FourTimes,
}

impl FieldFineness {
    /// How many texels of the field lie along one of the canonical size.
    #[must_use]
    pub const fn texels(self) -> u32 {
        match self {
            Self::Once => 1,
            Self::Twice => 2,
            Self::FourTimes => 4,
        }
    }
}

impl GlyphContent {
    /// Distance-field spread encoded into [`Self::Msdf`] channels, in texels of
    /// a field of [`Self::MSDF_CANONICAL_SIZE`], however fine the field is.
    pub const MSDF_PX_RANGE: f32 = 4.0;

    /// Canonical font size in texels per em used when caching reusable MSDF
    /// slots for transformed or 3D-projected text.
    pub const MSDF_CANONICAL_SIZE: f32 = 48.0;

    /// Bytes per texel in [`GlyphImage::data`].
    #[must_use]
    pub const fn bytes_per_texel(self) -> u32 {
        match self {
            Self::Mask => 1,
            Self::Subpixel | Self::Color | Self::Msdf(_) => 4,
        }
    }
}

/// A rasterised glyph: the bitmap and where it sits relative to the glyph's
/// origin.
///
/// `width`/`height` may be zero (a space, a control glyph); such an image
/// draws nothing and carries no data. [`try_new`](Self::try_new) validates the
/// complete row-major buffer before admitting an image; immutable accessors
/// preserve that byte-layout invariant for every rasterizer and atlas consumer.
/// A consumer cannot bypass buffer admission with a struct literal
/// (`tests/compile_fail/glyph_image_struct_literal.rs`), nor mutate the admitted
/// dimensions (`glyph_image_dimensions_are_private.rs`) or the borrowed pixel buffer
/// (`glyph_image_data_is_read_only.rs`): `tests/compile_fail.rs` pins each diagnostic,
/// beside a passing constructor-and-getter caller.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GlyphImage {
    /// Horizontal bearing: the bitmap's left edge relative to the origin's
    /// column, in device pixels.
    left: i32,
    /// Vertical bearing: the bitmap's top edge ABOVE the baseline row, in
    /// device pixels (a positive value moves the bitmap up).
    top: i32,
    /// Bitmap width in texels.
    width: u32,
    /// Bitmap height in texels.
    height: u32,
    /// How [`Self::data`] is laid out.
    content: GlyphContent,
    /// Row-major texels, `width * height * content.bytes_per_texel()` bytes.
    data: Vec<u8>,
}

/// Why a rasterized glyph's dimensions, format and bytes cannot form an image.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum GlyphImageError {
    /// The expected byte count cannot be represented in `usize`.
    #[error("glyph image byte count overflows usize")]
    SizeOverflow,
    /// The supplied buffer does not match the complete row-major image.
    #[error("glyph image needs {expected} bytes, got {actual}")]
    InvalidDataLength {
        /// Checked `width * height * content.bytes_per_texel()` byte count.
        expected: usize,
        /// Number of supplied bytes.
        actual: usize,
    },
}

impl GlyphImage {
    /// Admit a complete row-major mask or straight-alpha RGBA glyph bitmap.
    ///
    /// Either zero dimension denotes an empty glyph and requires an empty
    /// buffer, even when the other dimension is very large. Bearings are device
    /// pixel offsets and may span the entire `i32` range.
    ///
    /// # Errors
    ///
    /// [`GlyphImageError::SizeOverflow`] if the expected byte count does not fit
    /// `usize`; [`GlyphImageError::InvalidDataLength`] if the buffer has a
    /// different length. No image is admitted in either case.
    pub fn try_new(
        left: i32,
        top: i32,
        width: u32,
        height: u32,
        content: GlyphContent,
        data: Vec<u8>,
    ) -> Result<Self, GlyphImageError> {
        let expected =
            glyph_byte_len(width, height, content).ok_or(GlyphImageError::SizeOverflow)?;
        if data.len() != expected {
            return Err(GlyphImageError::InvalidDataLength {
                expected,
                actual: data.len(),
            });
        }
        Ok(Self {
            left,
            top,
            width,
            height,
            content,
            data,
        })
    }

    /// Horizontal bearing in device pixels, relative to the glyph origin.
    #[must_use]
    pub const fn left(&self) -> i32 {
        self.left
    }

    /// Vertical bearing in device pixels above the baseline.
    #[must_use]
    pub const fn top(&self) -> i32 {
        self.top
    }

    /// Bitmap width in texels.
    #[must_use]
    pub const fn width(&self) -> u32 {
        self.width
    }

    /// Bitmap height in texels.
    #[must_use]
    pub const fn height(&self) -> u32 {
        self.height
    }

    /// The format of this image's row-major texels.
    #[must_use]
    pub const fn content(&self) -> GlyphContent {
        self.content
    }

    /// The complete immutable row-major texel buffer.
    #[must_use]
    pub fn data(&self) -> &[u8] {
        &self.data
    }
}

/// Checked expected size, with empty glyphs admitted before any conversion or
/// multiplication of their unused dimension.
fn glyph_byte_len(width: u32, height: u32, content: GlyphContent) -> Option<usize> {
    if width == 0 || height == 0 {
        return Some(0);
    }
    usize::try_from(width)
        .ok()?
        .checked_mul(usize::try_from(height).ok()?)?
        .checked_mul(usize::try_from(content.bytes_per_texel()).ok()?)
}

/// Turns a glyph key into the bitmap an atlas uploads (ADR-0067, ADR-0416 §5).
///
/// The engine's atlas hashes `Key`, and on a miss asks for the bitmap. A
/// rasterizer is owned by whoever owns the atlas and is taken by `&mut`, so
/// rasterization shares no lock with shaping unless an implementation brings
/// one.
///
/// # Contract
///
/// - **Deterministic:** equal keys rasterize to equal images, however often
///   and in whatever order. The atlas asks for a key again after it evicted
///   it or reset, after the rasterizer answered `None`, and after it refused
///   the image as larger than the device's page; a page that grows copies the
///   texels it holds and asks for nothing.
/// - Images preserve the validated byte layout enforced by [`GlyphImage::try_new`].
/// - An empty glyph (a space) is `Some` with zero `width` or `height`.
/// - `None`: this rasterizer cannot draw the key (an unknown face or
///   variation, a size that is not finite and positive, synthesis outside
///   the rasterizer's bounds such as a skew steeper than
///   `Synthesis::MAX_SKEW_DEGREES` or more weight than
///   `Synthesis::MAX_EMBOLDEN_WEIGHT`). The atlas does not place the glyph and
///   asks again on its next use.
pub trait GlyphRasterizer {
    /// Identifies one bitmap.
    type Key: Copy + Eq + core::hash::Hash + core::fmt::Debug;

    /// The bitmap for `key`; see the trait's contract.
    fn rasterize(&mut self, key: Self::Key) -> Option<GlyphImage>;

    /// The bitmap for `key` in as few texels as it can be drawn from. The
    /// atlas asks for it where the one [`Self::rasterize`] gives finds no
    /// room; it is the same one unless a rasterizer has a smaller, as a
    /// distance field of [`FieldFineness::Once`] is (ADR-0620 §3).
    fn rasterize_compact(&mut self, key: Self::Key) -> Option<GlyphImage> {
        self.rasterize(key)
    }
}
