//! A colour bitmap strike drawn smaller than its own size averages every
//! texel each pixel covers (ADR-0471 §2): a 136 ppem emoji strike drawn at
//! 16 px shrinks 8.5 times, and a filter that reads a few texels per pixel
//! aliases.

use std::sync::Arc;

use flui_painting::glyphs::{
    FaceKey, FontBytes, FontRasterizer, GlyphContent, GlyphKey, GlyphRasterizer, SubpixelBin,
};
use flui_painting::testing::sbix_strike_font;

/// The strike's size, in pixels per em and in texels a side: an emoji
/// font's usual strike.
const STRIKE: u32 = 136;

/// A strike whose texels change every column and row: red and blue columns
/// in turn, and rows transparent (a green no average may show), half and
/// fully opaque in turn.
fn striped() -> Vec<u8> {
    let mut rgba = Vec::with_capacity((STRIKE * STRIKE * 4) as usize);
    for y in 0..STRIKE {
        for x in 0..STRIKE {
            let texel = match (y % 3, x % 2) {
                (0, _) => [0, 255, 0, 0],
                (row, 0) => [255, 0, 0, if row == 1 { 128 } else { 255 }],
                (row, _) => [0, 0, 255, if row == 1 { 128 } else { 255 }],
            };
            rgba.extend_from_slice(&texel);
        }
    }
    rgba
}

/// `src` (`STRIKE` texels a side) shrunk to `side` by the area each
/// destination pixel covers: every source texel weighted by its overlap with
/// the pixel's footprint, in premultiplied space, then unpremultiplied.
fn area_reference(src: &[u8], side: u32) -> Vec<u8> {
    let scale = f64::from(STRIKE) / f64::from(side);
    let overlap = |texel: u32, low: f64| {
        let (start, end) = (f64::from(texel), f64::from(texel) + 1.0);
        (end.min(low + scale) - start.max(low)).max(0.0)
    };
    let mut out = Vec::new();
    for j in 0..side {
        for i in 0..side {
            let (left, top) = (f64::from(i) * scale, f64::from(j) * scale);
            let mut sum = [0.0_f64; 4];
            for y in 0..STRIKE {
                let height = overlap(y, top);
                if height == 0.0 {
                    continue;
                }
                for x in 0..STRIKE {
                    let area = overlap(x, left) * height;
                    if area == 0.0 {
                        continue;
                    }
                    let at = ((y * STRIKE + x) * 4) as usize;
                    let alpha = f64::from(src[at + 3]) / 255.0;
                    for (channel, total) in sum[..3].iter_mut().enumerate() {
                        *total += f64::from(src[at + channel]) / 255.0 * alpha * area;
                    }
                    sum[3] += alpha * area;
                }
            }
            let alpha = sum[3] / (scale * scale);
            let colour = |total: f64| {
                if alpha > 0.0 {
                    total / (scale * scale) / alpha
                } else {
                    0.0
                }
            };
            for channel in [colour(sum[0]), colour(sum[1]), colour(sum[2]), alpha] {
                out.push((channel.clamp(0.0, 1.0) * 255.0).round() as u8);
            }
        }
    }
    out
}

/// A 136 ppem strike drawn at 16 px (8.5 times smaller) and at 20 px (6.8
/// times) matches the area-filter reference within 2 of 255 on every
/// channel of every pixel.
pub(crate) fn a_strike_drawn_smaller_averages_the_texels_each_pixel_covers() {
    let strike = striped();
    let face = FaceKey {
        blob_id: 1,
        index: 0,
    };
    let mut rasterizer = FontRasterizer::new();
    rasterizer
        .fonts_mut()
        .register_face(
            face,
            Arc::new(sbix_strike_font(STRIKE as u16, STRIKE, STRIKE, &strike)) as FontBytes,
        )
        .expect("the generated strike font is a face");
    for side in [16_u32, 20] {
        // Glyph 1 is the font's `'A'`.
        let image = rasterizer
            .rasterize(GlyphKey::new(face, 1, side as f32, SubpixelBin::Zero))
            .expect("the strike is drawn");
        assert_eq!(
            image.content(),
            GlyphContent::Color,
            "{side} px: a colour bitmap"
        );
        assert_eq!(
            [image.width(), image.height()],
            [side, side],
            "{side} px: the strike shrinks to the size"
        );
        let reference = area_reference(&strike, side);
        let worst = image
            .data()
            .iter()
            .zip(&reference)
            .map(|(got, want)| got.abs_diff(*want))
            .max()
            .expect("the image has texels");
        assert!(
            worst <= 2,
            "{side} px: every channel is within 2 of the area-filter reference, worst {worst}"
        );
    }
}
