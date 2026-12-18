//! Whether a glyph draws as a colour image, and the box that image can ink,
//! read from the face's tables without rasterizing it: a renderer that draws
//! colour glyphs another way than outlines (ADR-0471 §2) routes and culls a
//! glyph before it asks for its bitmap.

use skrifa::{
    FontRef, GlyphId, MetadataProvider,
    bitmap::{BitmapData, Origin},
    instance::{LocationRef, Size},
    raw::TableProvider,
};

/// A glyph its face draws as a colour image, a `COLR` paint or an embedded
/// colour bitmap ([`FontRegistry::colour_glyph`](super::FontRegistry::colour_glyph)).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ColourGlyph {
    /// The box the image can ink, `[left, top, right, bottom]` in ems from
    /// the glyph's pen position on its baseline, y down; `None` where the
    /// face states no bound for the glyph.
    pub ink_ems: Option<[f32; 4]>,
}

/// `glyph_id` of `font` as the rasterizer draws it: its `COLR` paint first,
/// then its colour bitmap, in the order `FontRasterizer` tries them; `None`
/// for a glyph drawn from its outline.
pub(super) fn colour_glyph(
    font: &FontRef<'_>,
    glyph_id: u16,
    has_colr: bool,
    has_bitmaps: bool,
) -> Option<ColourGlyph> {
    let glyph = GlyphId::from(glyph_id);
    let upem = font
        .head()
        .ok()
        .map(|head| f32::from(head.units_per_em()))
        .filter(|upem| *upem > 0.0)?;
    if has_colr && let Some(paint) = font.color_glyphs().get(glyph) {
        // A `COLRv1` clip box bounds the paint; otherwise the paint draws
        // outlines of the face, which its `head` box bounds.
        let ink = paint
            .bounding_box(LocationRef::default(), Size::unscaled())
            .map(|clip| [clip.x_min, clip.y_min, clip.x_max, clip.y_max])
            .or_else(|| {
                font.head().ok().map(|head| {
                    [head.x_min(), head.y_min(), head.x_max(), head.y_max()].map(f32::from)
                })
            })
            .map(|[x_min, y_min, x_max, y_max]| {
                [x_min / upem, -y_max / upem, x_max / upem, -y_min / upem]
            });
        return Some(ColourGlyph {
            ink_ems: ink.filter(|ink| is_box(*ink)),
        });
    }
    if !has_bitmaps {
        return None;
    }
    let bitmap = font
        .bitmap_strikes()
        .glyph_for_size(Size::unscaled(), glyph)?;
    if matches!(bitmap.data, BitmapData::Mask(_)) {
        return None;
    }
    // The placement `bitmap::rasterize_color_bitmap` gives the image, in ems.
    let ink = (bitmap.width > 0 && bitmap.height > 0 && bitmap.ppem_x > 0.0 && bitmap.ppem_y > 0.0)
        .then(|| {
            let (width, height) = (
                bitmap.width as f32 / bitmap.ppem_x,
                bitmap.height as f32 / bitmap.ppem_y,
            );
            let left = bitmap.bearing_x / upem + bitmap.inner_bearing_x / bitmap.ppem_x;
            let above = bitmap.bearing_y / upem
                + bitmap.inner_bearing_y / bitmap.ppem_y
                + match bitmap.placement_origin {
                    Origin::TopLeft => 0.0,
                    Origin::BottomLeft => height,
                };
            [left, -above, left + width, -above + height]
        })
        .filter(|ink| is_box(*ink));
    Some(ColourGlyph { ink_ems: ink })
}

/// Whether `[left, top, right, bottom]` is finite and not inverted.
fn is_box(ink: [f32; 4]) -> bool {
    let [left, top, right, bottom] = ink;
    ink.iter().all(|edge| edge.is_finite()) && left <= right && top <= bottom
}
