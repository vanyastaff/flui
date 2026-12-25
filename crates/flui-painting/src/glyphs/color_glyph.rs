//! Whether a glyph draws as a colour image, and where that image lies, found
//! without drawing it: a renderer that draws colour glyphs another way than
//! outlines (ADR-0471 §2) routes a glyph by the first and culls it by the
//! second before it asks for its bitmap.

use skrifa::{FontRef, GlyphId, MetadataProvider, bitmap::BitmapData, instance::Size};

/// What [`FontRasterizer::color_image`](super::FontRasterizer::color_image)
/// finds a key's raster to be.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ColorImage {
    /// A colour image `width × height` pixels, its top-left `left` pixels
    /// right of the pen and `top` pixels above the baseline, as
    /// [`GlyphImage`](super::GlyphImage) places it. A paint that inks
    /// nothing is `0 × 0`.
    Image {
        /// Pixels from the pen to the image's left edge.
        left: i32,
        /// Pixels from the baseline up to the image's top edge.
        top: i32,
        /// The image's width in pixels.
        width: u32,
        /// The image's height in pixels.
        height: u32,
    },
    /// The glyph's colour paint at this size (its `COLR` paint, or its `SVG `
    /// glyph where no `COLR` paint fits) is `width × height` pixels, more
    /// than `max_axis` on a side, which the compositor does not draw: the
    /// raster is the glyph's outline instead. A paint whose layers or passes
    /// would cover more pixels than their bounds has a smaller `max_axis`
    /// than the canvas's own.
    Oversized {
        /// The paint's width in pixels.
        width: u32,
        /// The paint's height in pixels.
        height: u32,
        /// The most pixels a side of a colour image can have.
        max_axis: u32,
    },
}

/// Whether `glyph_id` of `font` draws as a colour image at some size from a
/// `COLR` paint or an embedded colour bitmap. The registry asks it beside
/// the `SVG ` glyph the subset reads, which `FontRasterizer` tries between
/// the two.
pub(super) fn is_color_glyph(
    font: &FontRef<'_>,
    glyph_id: u16,
    has_colr: bool,
    has_bitmaps: bool,
) -> bool {
    let glyph = GlyphId::from(glyph_id);
    if has_colr && font.color_glyphs().get(glyph).is_some() {
        return true;
    }
    has_bitmaps
        && font
            .bitmap_strikes()
            .glyph_for_size(Size::unscaled(), glyph)
            .is_some_and(|bitmap| !matches!(bitmap.data, BitmapData::Mask(_)))
}
