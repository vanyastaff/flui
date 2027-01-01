//! A colour bitmap strike drawn at another size than its own (ADR-0413 §2).
//! Smaller, it averages every texel each pixel covers: a 136 ppem emoji
//! strike drawn at 16 px shrinks 8.5 times, and a filter that reads a few
//! texels per pixel aliases. Larger, it interpolates between texels.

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
#[test]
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

/// The side of the small strike drawn larger than its size.
const SMALL: u32 = 10;

/// A small strike with no symmetry: every texel's colour and alpha differ
/// from its neighbours', so a weight given to the wrong texel shows.
fn scattered() -> Vec<u8> {
    let mut rgba = Vec::with_capacity((SMALL * SMALL * 4) as usize);
    for y in 0..SMALL {
        for x in 0..SMALL {
            let at = x * 37 + y * 91;
            rgba.extend_from_slice(&[
                (at % 256) as u8,
                ((at * 7) % 256) as u8,
                ((x * 25) % 256) as u8,
                [255, 128, 0, 200][((x + 2 * y) % 4) as usize],
            ]);
        }
    }
    rgba
}

/// `src` (`SMALL` texels a side) grown to `side` by interpolating, on each
/// axis, the two texels around each destination texel's centre, in
/// premultiplied space, then unpremultiplied.
fn tent_reference(src: &[u8], side: u32) -> Vec<u8> {
    let scale = f64::from(SMALL) / f64::from(side);
    // Per destination index: the texel below the centre and the weight of
    // the one after it.
    let taps = |index: u32| {
        let centre = ((f64::from(index) + 0.5) * scale - 0.5).clamp(0.0, f64::from(SMALL - 1));
        let below = centre.floor();
        (below as u32, centre - below)
    };
    let mut out = Vec::new();
    for j in 0..side {
        let (row, row_t) = taps(j);
        for i in 0..side {
            let (column, column_t) = taps(i);
            let mut sum = [0.0_f64; 4];
            for (y, wy) in [(row, 1.0 - row_t), ((row + 1).min(SMALL - 1), row_t)] {
                for (x, wx) in [
                    (column, 1.0 - column_t),
                    ((column + 1).min(SMALL - 1), column_t),
                ] {
                    let at = ((y * SMALL + x) * 4) as usize;
                    let alpha = f64::from(src[at + 3]) / 255.0;
                    let weight = wx * wy;
                    for (channel, total) in sum[..3].iter_mut().enumerate() {
                        *total += f64::from(src[at + channel]) / 255.0 * alpha * weight;
                    }
                    sum[3] += alpha * weight;
                }
            }
            let alpha = sum[3];
            let colour = |total: f64| if alpha > 1e-5 { total / alpha } else { 0.0 };
            for channel in [colour(sum[0]), colour(sum[1]), colour(sum[2]), alpha] {
                out.push((channel.clamp(0.0, 1.0) * 255.0).round() as u8);
            }
        }
    }
    out
}

/// A 10 ppem strike drawn at 13 px and at 24 px matches a bilinear
/// reference within 2 of 255 on every channel of every pixel: each pixel
/// weighs the two texels around its centre on each axis.
#[test]
pub(crate) fn a_strike_drawn_larger_interpolates_between_its_texels() {
    let strike = scattered();
    let face = FaceKey {
        blob_id: 2,
        index: 0,
    };
    let mut rasterizer = FontRasterizer::new();
    rasterizer
        .fonts_mut()
        .register_face(
            face,
            Arc::new(sbix_strike_font(SMALL as u16, SMALL, SMALL, &strike)) as FontBytes,
        )
        .expect("the generated strike font is a face");
    for side in [13_u32, 24] {
        let image = rasterizer
            .rasterize(GlyphKey::new(face, 1, side as f32, SubpixelBin::Zero))
            .expect("the strike is drawn");
        assert_eq!(
            [image.width(), image.height()],
            [side, side],
            "{side} px: the strike grows to the size"
        );
        let reference = tent_reference(&strike, side);
        let worst = image
            .data()
            .iter()
            .zip(&reference)
            .map(|(got, want)| got.abs_diff(*want))
            .max()
            .expect("the image has texels");
        assert!(
            worst <= 2,
            "{side} px: every channel is within 2 of the bilinear reference, worst {worst}"
        );
    }
}
