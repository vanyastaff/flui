//! A colour glyph at rest: its image at the device size, or at the largest size that is drawn,
//! magnified to it (ADR-0471 §2).

use flui_painting::glyphs::{ColorImage, GlyphKey, SubpixelBin};
use flui_painting::{GridPlacement, ShapedGlyph};

use super::{GlyphDraw, RunFill, field_quad_bounds, ink_key, outside_scissor};
use crate::{
    record::glyph_quad::GlyphInstance,
    record::instancing::{GlyphPage, GlyphPageKind, PlacedGlyphInstance},
    resources::glyph_atlas::{GlyphSlotKind, TextAtlas},
};

/// The largest device size, in pixels per em, a colour glyph at rest is
/// rasterized at (ADR-0471 §2): a side of its image at that size costs up to
/// 256 KiB of the colour page, and above it the image at this size is
/// magnified.
pub(crate) const COLOR_MAX_DEVICE_SIZE: f32 = 256.0;

/// How many smaller sizes a colour glyph at rest whose image is wider than
/// the compositor draws is asked at before it keeps its field image: each
/// size is chosen to fit within two pixels, so the second covers a box the
/// first's rounding left a pixel too wide, and the rest a paint whose box
/// does not shrink with its size.
const OVERSIZED_ASKS: usize = 4;

/// What [`resting_color_glyph`] made of a colour glyph.
pub(super) enum RestingColor {
    /// Its quad on the grid, sampled from its colour image, in the fill's
    /// colour, before the ink's silhouette and the clip.
    Letter(GlyphInstance),
    /// The same with a smaller size's image magnified to the device size.
    Magnified(PlacedGlyphInstance),
    /// Nothing to draw: off the grid's coordinates, an image with no texels,
    /// or an image the scissor shows none of.
    Skipped,
    /// The atlas could not place its image: it draws its field image.
    Unplaced,
    /// No size up to its device size rasterizes to a colour image the
    /// compositor draws: it draws its field image.
    NotColor,
}

/// A colour glyph of a run on the field route drawn on the device grid, at
/// its device size up to [`COLOR_MAX_DEVICE_SIZE`] and above it that size's
/// image magnified about its pen (ADR-0471 §2). Where the image at that size
/// is wider than the compositor draws, the largest size that fits is drawn
/// magnified instead, never the glyph's outline as a mask.
pub(super) fn resting_color_glyph(
    atlas: &mut TextAtlas,
    placement: &GridPlacement,
    glyph: &ShapedGlyph,
    GlyphDraw { ink, cull, .. }: GlyphDraw,
    fill: RunFill,
) -> RestingColor {
    let Some(placed) = placement.place(glyph) else {
        return RestingColor::Skipped;
    };
    let Some((raster_key, image)) = color_raster(atlas, placed.key) else {
        return RestingColor::NotColor;
    };
    let pen = [
        placed.x as f32 + placed.key.x_bin().offset(),
        placed.y as f32,
    ];
    let [left, top] = image.offset;
    let [width, height] = image.size;
    // On the grid at the device size the image's box is whole pixels from
    // the placed origin; smaller, it is that size's box magnified about the
    // pen.
    let quad = if raster_key == placed.key {
        let x = i64::from(placed.x) + i64::from(left);
        let y = i64::from(placed.y) - i64::from(top);
        ColorQuad::Grid([x, y, i64::from(width), i64::from(height)])
    } else {
        let ratio = placed.key.size() / raster_key.size();
        ColorQuad::Magnified {
            linear: [ratio, 0.0, 0.0, ratio],
            dst_rect: [left as f32, -(top as f32), width as f32, height as f32],
        }
    };
    // Culled against the scissor from the box the rasterizer places the
    // image at, before it is rasterized: a paragraph of emoji larger than its
    // viewport would otherwise rasterize every one, and the invisible ones
    // would fill the colour page and evict the visible ones.
    let visible = match quad {
        ColorQuad::Grid([x, y, w, h]) => !outside_scissor(cull, x, y, w, h),
        ColorQuad::Magnified { linear, dst_rect } => field_quad_bounds(linear, pen, dst_rect)
            .is_some_and(|(x, y, w, h)| !outside_scissor(cull, x, y, w, h)),
    };
    if !visible || width == 0 || height == 0 {
        return RestingColor::Skipped;
    }
    let raster_key = ink_key(atlas, ink, raster_key, fill.foreground);
    let Some(slot) = atlas.slot(raster_key) else {
        return RestingColor::Unplaced;
    };
    if slot.kind != GlyphSlotKind::Color {
        return RestingColor::NotColor;
    }
    debug_assert_eq!(
        (slot.left, slot.top, slot.size),
        (left, top, image.size),
        "BUG: the rasterizer places a colour image where `color_image` said it would"
    );
    let page = GlyphPage::new(GlyphPageKind::Color);
    match quad {
        ColorQuad::Grid([x, y, ..]) => {
            let at = [x as f32, y as f32];
            GlyphInstance::new(at, slot.size, slot.texel, page, fill.rgba)
                .map_or(RestingColor::Skipped, RestingColor::Letter)
        }
        ColorQuad::Magnified { linear, dst_rect } => RestingColor::Magnified(
            PlacedGlyphInstance::with_rgba(dst_rect, slot.texel, page, fill.rgba)
                .with_affine(linear, pen),
        ),
    }
}

/// Where a resting colour glyph's image lands.
#[derive(Clone, Copy)]
enum ColorQuad {
    /// `[x, y, w, h]` device pixels, at the device size.
    Grid([i64; 4]),
    /// `dst_rect`, about the pen, mapped by `linear`: a smaller size's
    /// image magnified to the device size.
    Magnified {
        linear: [f32; 4],
        dst_rect: [f32; 4],
    },
}

/// A colour image's box: its top-left `offset` (`left`, and `top` up from
/// the baseline) and its `size`, in pixels.
#[derive(Clone, Copy)]
struct ColorBox {
    offset: [i32; 2],
    size: [u32; 2],
}

/// The key a colour glyph placed at `placed` is rasterized at, and its
/// image's box: `placed` up to [`COLOR_MAX_DEVICE_SIZE`], that size above
/// it, and a smaller size where the image there is wider than the
/// compositor draws. `None` where no such size draws a colour image.
fn color_raster(atlas: &mut TextAtlas, placed: GlyphKey) -> Option<(GlyphKey, ColorBox)> {
    let at_size = |size: f32| {
        GlyphKey::new(placed.face(), placed.glyph_id(), size, SubpixelBin::Zero)
            .with_variation(placed.variation())
            .with_synthesis(placed.synthesis())
    };
    let mut key = if placed.size() > COLOR_MAX_DEVICE_SIZE {
        at_size(COLOR_MAX_DEVICE_SIZE)
    } else {
        placed
    };
    for _ in 0..OVERSIZED_ASKS {
        match atlas.rasterizer_mut().color_image(key)? {
            ColorImage::Image {
                left,
                top,
                width,
                height,
            } => {
                let image = ColorBox {
                    offset: [left, top],
                    size: [width, height],
                };
                return Some((key, image));
            }
            ColorImage::Oversized {
                width,
                height,
                max_axis,
            } => {
                let fit = max_axis.saturating_sub(2) as f32 / width.max(height) as f32;
                key = at_size(key.size() * fit);
            }
            _ => return None,
        }
    }
    None
}
