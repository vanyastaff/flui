//! Embedded colour bitmap strike decoding (`CBDT`, `sbix`, `EBDT`) over `skrifa`
//! and `yazi` zlib streams.

use skrifa::{
    FontRef, GlyphId, MetadataProvider,
    bitmap::{BitmapData, Origin as BitmapOrigin},
    instance::Size,
    raw::TableProvider,
};

use super::{GlyphContent, GlyphImage};

/// Maximum decoded dimension per axis admitted from an embedded font bitmap.
const MAX_BITMAP_AXIS: u32 = 4096;

const PNG_SIG: [u8; 8] = [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A];

pub(super) fn rasterize_color_bitmap(
    font: &FontRef<'_>,
    glyph_id: GlyphId,
    skrifa_size: Size,
    requested_size: f32,
) -> Option<GlyphImage> {
    let strikes = font.bitmap_strikes();
    let bitmap = strikes.glyph_for_size(skrifa_size, glyph_id)?;

    let (src_w, src_h, src_rgba) = match bitmap.data {
        BitmapData::Png(png_bytes) => decode_png_rgba(png_bytes)?,
        BitmapData::Bgra(bgra_bytes) => {
            if bitmap.width == 0
                || bitmap.height == 0
                || bitmap.width > MAX_BITMAP_AXIS
                || bitmap.height > MAX_BITMAP_AXIS
            {
                return None;
            }
            let pixel_count = (bitmap.width as usize).checked_mul(bitmap.height as usize)?;
            let expected = pixel_count.checked_mul(4)?;
            if bgra_bytes.len() < expected {
                return None;
            }
            let mut rgba = Vec::with_capacity(expected);
            for chunk in bgra_bytes[..expected].as_chunks::<4>().0 {
                let (blue, green, red, alpha) = (chunk[0], chunk[1], chunk[2], chunk[3]);
                let (ur, ug, ub) = unpremultiply_u8(red, green, blue, alpha);
                rgba.extend_from_slice(&[ur, ug, ub, alpha]);
            }
            (bitmap.width, bitmap.height, rgba)
        }
        // Monochrome `EBDT` masks yield to scalable outlines unless asked for explicitly.
        BitmapData::Mask(_) => return None,
    };

    if src_w == 0 || src_h == 0 {
        return GlyphImage::try_new(0, 0, 0, 0, GlyphContent::Color, Vec::new()).ok();
    }

    let placed = place_bitmap(font, &bitmap, src_w, src_h, requested_size);
    let final_rgba = if placed.width == src_w && placed.height == src_h {
        src_rgba
    } else {
        resample(&src_rgba, src_w, src_h, placed.width, placed.height)
    };

    GlyphImage::try_new(
        placed.left,
        placed.top,
        placed.width,
        placed.height,
        GlyphContent::Color,
        final_rgba,
    )
    .ok()
}

/// The pixels a colour bitmap's image covers, as [`rasterize_color_bitmap`]
/// places it: `left`, and `top` up from the baseline, of its top-left, and
/// its size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct BitmapBox {
    pub left: i32,
    pub top: i32,
    pub width: u32,
    pub height: u32,
}

/// The box [`rasterize_color_bitmap`] places `glyph_id`'s image at, with the
/// same arguments, without decoding it: the strike's image size is read from
/// its PNG header or its stated size. `None` where it draws no colour image.
pub(super) fn color_bitmap_box(
    font: &FontRef<'_>,
    glyph_id: GlyphId,
    skrifa_size: Size,
    requested_size: f32,
) -> Option<BitmapBox> {
    let bitmap = font
        .bitmap_strikes()
        .glyph_for_size(skrifa_size, glyph_id)?;
    let (src_w, src_h) = match bitmap.data {
        BitmapData::Png(png_bytes) => png_size(png_bytes)?,
        BitmapData::Bgra(_) => {
            if bitmap.width == 0
                || bitmap.height == 0
                || bitmap.width > MAX_BITMAP_AXIS
                || bitmap.height > MAX_BITMAP_AXIS
            {
                return None;
            }
            (bitmap.width, bitmap.height)
        }
        BitmapData::Mask(_) => return None,
    };
    Some(place_bitmap(font, &bitmap, src_w, src_h, requested_size))
}

/// Where a `src_w × src_h` strike image of `bitmap` lands at
/// `requested_size` pixels per em, and its size there.
fn place_bitmap(
    font: &FontRef<'_>,
    bitmap: &skrifa::bitmap::BitmapGlyph<'_>,
    src_w: u32,
    src_h: u32,
    requested_size: f32,
) -> BitmapBox {
    let upem = font
        .head()
        .ok()
        .map_or(0.0, |h| f32::from(h.units_per_em()));
    let font_scale = if upem > 0.0 {
        requested_size / upem
    } else {
        0.0
    };
    let scale_x = if bitmap.ppem_x > 0.0 {
        requested_size / bitmap.ppem_x
    } else {
        1.0
    };
    let scale_y = if bitmap.ppem_y > 0.0 {
        requested_size / bitmap.ppem_y
    } else {
        1.0
    };

    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "positive clamped bitmap extents"
    )]
    let dst_w = ((src_w as f32 * scale_x).round().max(1.0) as u32).min(MAX_BITMAP_AXIS);
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "positive clamped bitmap extents"
    )]
    let dst_h = ((src_h as f32 * scale_y).round().max(1.0) as u32).min(MAX_BITMAP_AXIS);

    let left_f = bitmap.bearing_x * font_scale + bitmap.inner_bearing_x * scale_x;
    let top_f = match bitmap.placement_origin {
        BitmapOrigin::TopLeft => bitmap.bearing_y * font_scale + bitmap.inner_bearing_y * scale_y,
        BitmapOrigin::BottomLeft => {
            bitmap.bearing_y * font_scale + bitmap.inner_bearing_y * scale_y + dst_h as f32
        }
    };
    #[expect(
        clippy::cast_possible_truncation,
        reason = "finite scaled bearings fit i32"
    )]
    let left = left_f.round() as i32;
    #[expect(
        clippy::cast_possible_truncation,
        reason = "finite scaled bearings fit i32"
    )]
    let top = top_f.round() as i32;
    BitmapBox {
        left,
        top,
        width: dst_w,
        height: dst_h,
    }
}

/// A PNG's size from its `IHDR`, refused as [`decode_png_rgba`] refuses it:
/// a header that is not one, or a side of zero or above [`MAX_BITMAP_AXIS`].
fn png_size(png: &[u8]) -> Option<(u32, u32)> {
    if png.len() < 33 || png[..8] != PNG_SIG {
        return None;
    }
    if read_u32_be(png, 8)? != 13 || png.get(12..16)? != b"IHDR" {
        return None;
    }
    let width = read_u32_be(png, 16)?;
    let height = read_u32_be(png, 20)?;
    if width == 0 || height == 0 || width > MAX_BITMAP_AXIS || height > MAX_BITMAP_AXIS {
        return None;
    }
    Some((width, height))
}

#[inline]
fn unpremultiply_u8(red: u8, green: u8, blue: u8, alpha: u8) -> (u8, u8, u8) {
    if alpha == 0 {
        (0, 0, 0)
    } else if alpha == 255 {
        (red, green, blue)
    } else {
        let a32 = u32::from(alpha);
        let un = |chan: u8| -> u8 {
            let val = (u32::from(chan) * 255 + a32 / 2) / a32;
            val.min(255) as u8
        };
        (un(red), un(green), un(blue))
    }
}

/// The source texels each destination texel reads along one axis, and their
/// weights.
struct AxisTaps {
    /// Per destination texel, in order.
    spans: Vec<TapSpan>,
    /// Every span's weights, each span's summing to 1.
    weights: Vec<f32>,
}

/// The source texels one destination texel reads along an axis: `first` and
/// the texels after it, one per weight in `AxisTaps::weights[weights]`.
struct TapSpan {
    first: usize,
    weights: std::ops::Range<usize>,
}

impl AxisTaps {
    /// Taps resampling `src` texels to `dst` texels, both non-zero.
    ///
    /// Shrinking, a destination texel's footprint covers `src / dst` source
    /// texels and it averages them by how much of each the footprint covers
    /// (an area, or box, filter, fractional edges weighted): a 136 ppem strike
    /// drawn at 16 px reads every texel under each pixel, where two
    /// interpolation taps 8.5 texels apart skip most of them and alias.
    /// Growing, or at the same size, it interpolates the two texels around
    /// its centre (a tent, bilinear across both axes); a box narrower than a
    /// texel would read one texel, nearest-neighbour.
    fn new(src: u32, dst: u32) -> Self {
        let (src_len, dst_len) = (f64::from(src), f64::from(dst));
        let scale = src_len / dst_len;
        let mut spans = Vec::with_capacity(dst as usize);
        let mut weights = Vec::new();
        for index in 0..dst {
            let start = weights.len();
            let first = if scale > 1.0 {
                let low = f64::from(index) * scale;
                let high = ((f64::from(index) + 1.0) * scale).min(src_len);
                #[expect(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "the footprint lies in 0..=src, which usize holds"
                )]
                let (first, end) = (
                    low.floor() as usize,
                    (high.ceil() as usize).min(src as usize),
                );
                for texel in first..end {
                    let left = (texel as f64).max(low);
                    let right = (texel as f64 + 1.0).min(high);
                    #[expect(
                        clippy::cast_possible_truncation,
                        reason = "a share of one texel, in 0..=1"
                    )]
                    weights.push(((right - left).max(0.0) / scale) as f32);
                }
                first
            } else {
                let centre = ((f64::from(index) + 0.5) * scale - 0.5).clamp(0.0, src_len - 1.0);
                let floor = centre.floor();
                #[expect(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "clamped to 0..src"
                )]
                let first = floor as usize;
                #[expect(clippy::cast_possible_truncation, reason = "a fraction in 0..1")]
                let fraction = (centre - floor) as f32;
                if fraction > 0.0 && first + 1 < src as usize {
                    weights.extend_from_slice(&[1.0 - fraction, fraction]);
                } else {
                    weights.push(1.0);
                }
                first
            };
            spans.push(TapSpan {
                first,
                weights: start..weights.len(),
            });
        }
        Self { spans, weights }
    }

    fn weights(&self, span: &TapSpan) -> &[f32] {
        &self.weights[span.weights.clone()]
    }
}

/// `src`, straight-alpha RGBA of `src_w × src_h`, resampled to `dst_w ×
/// dst_h` through [`AxisTaps`] on each axis. Texels are weighted in
/// premultiplied space, so a transparent texel's colour does not bleed into
/// its neighbours, and the result is unpremultiplied.
fn resample(src: &[u8], src_w: u32, src_h: u32, dst_w: u32, dst_h: u32) -> Vec<u8> {
    let columns = AxisTaps::new(src_w, dst_w);
    let rows = AxisTaps::new(src_h, dst_h);
    let stride = src_w as usize * 4;
    let mut out = Vec::with_capacity(dst_w as usize * dst_h as usize * 4);
    for row in &rows.spans {
        let row_weights = rows.weights(row);
        for column in &columns.spans {
            let column_weights = columns.weights(column);
            let mut premultiplied = [0.0_f32; 4];
            for (dy, row_weight) in row_weights.iter().enumerate() {
                let line = (row.first + dy) * stride;
                for (dx, column_weight) in column_weights.iter().enumerate() {
                    let at = line + (column.first + dx) * 4;
                    let texel = &src[at..at + 4];
                    let alpha = f32::from(texel[3]) / 255.0;
                    let weight = row_weight * column_weight;
                    let covered = alpha * weight;
                    for (sum, channel) in premultiplied[..3].iter_mut().zip(&texel[..3]) {
                        *sum += f32::from(*channel) / 255.0 * covered;
                    }
                    premultiplied[3] += covered;
                }
            }
            let alpha = premultiplied[3].clamp(0.0, 1.0);
            let [red, green, blue] = if alpha > 1e-5 {
                [
                    (premultiplied[0] / alpha).clamp(0.0, 1.0),
                    (premultiplied[1] / alpha).clamp(0.0, 1.0),
                    (premultiplied[2] / alpha).clamp(0.0, 1.0),
                ]
            } else {
                [0.0; 3]
            };
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "clamped to 0..=255"
            )]
            out.extend([red, green, blue, alpha].map(|channel| (channel * 255.0).round() as u8));
        }
    }
    out
}

fn read_u32_be(bytes: &[u8], offset: usize) -> Option<u32> {
    let slice = bytes.get(offset..offset + 4)?;
    Some(u32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

/// Decodes a non-interlaced embedded PNG strike (`sbix` / `CBDT`) into straight RGBA8.
fn decode_png_rgba(png: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let (width, height) = png_size(png)?;
    let bit_depth = *png.get(24)?;
    let color_type = *png.get(25)?;
    let compression = *png.get(26)?;
    let filter = *png.get(27)?;
    let interlace = *png.get(28)?;
    if compression != 0 || filter != 0 || interlace != 0 {
        return None;
    }

    let channels: usize = match color_type {
        0 | 3 => 1,
        2 => 3,
        4 => 2,
        6 => 4,
        _ => return None,
    };
    let valid_depth = match color_type {
        0 | 3 => matches!(bit_depth, 1 | 2 | 4 | 8 | 16) && !(color_type == 3 && bit_depth == 16),
        2 | 4 | 6 => matches!(bit_depth, 8 | 16),
        _ => false,
    };
    if !valid_depth {
        return None;
    }

    let mut palette: Vec<[u8; 3]> = Vec::new();
    let mut trns: Vec<u8> = Vec::new();
    let mut idat = Vec::new();
    let mut cursor = 33usize;

    while cursor + 8 <= png.len() {
        let chunk_len = read_u32_be(png, cursor)? as usize;
        let chunk_type = png.get(cursor + 4..cursor + 8)?;
        let data_start = cursor + 8;
        let data_end = data_start.checked_add(chunk_len)?;
        let chunk_end = data_end.checked_add(4)?;
        if chunk_end > png.len() {
            return None;
        }
        let chunk_data = &png[data_start..data_end];
        match chunk_type {
            b"PLTE" => {
                palette.clear();
                for &rgb in chunk_data.as_chunks::<3>().0 {
                    palette.push(rgb);
                }
            }
            b"tRNS" => {
                trns.clear();
                trns.extend_from_slice(chunk_data);
            }
            b"IDAT" => {
                idat.extend_from_slice(chunk_data);
            }
            b"IEND" => break,
            _ => {}
        }
        cursor = chunk_end;
    }

    if idat.is_empty() {
        return None;
    }

    let bits_per_pixel = channels * usize::from(bit_depth);
    let stride = (width as usize * bits_per_pixel).div_ceil(8);
    let bpp_filter = bits_per_pixel.div_ceil(8).max(1);
    let expected_raw = (height as usize).checked_mul(stride.checked_add(1)?)?;
    // Cap inflated buffer to the exact filtered scanline byte count (`height * (1 + stride)`).
    let max_inflated = (MAX_BITMAP_AXIS as usize) * (MAX_BITMAP_AXIS as usize) * 8 + 8192;
    if expected_raw > max_inflated {
        return None;
    }

    let inflated = crate::paint::ktx2::decompress_zlib_exact(&idat, expected_raw)?;

    let mut prev_row = vec![0u8; stride];
    let mut cur_row = vec![0u8; stride];
    let mut rgba = Vec::with_capacity((width as usize) * (height as usize) * 4);

    for y in 0..(height as usize) {
        let row_start = y * (stride + 1);
        let filter_kind = inflated[row_start];
        let src = &inflated[row_start + 1..row_start + 1 + stride];
        for i in 0..stride {
            let raw = src[i];
            let a = if i >= bpp_filter {
                cur_row[i - bpp_filter]
            } else {
                0
            };
            let b = prev_row[i];
            let c = if i >= bpp_filter {
                prev_row[i - bpp_filter]
            } else {
                0
            };
            cur_row[i] = match filter_kind {
                0 => raw,
                1 => raw.wrapping_add(a),
                2 => raw.wrapping_add(b),
                3 => raw.wrapping_add(u16::midpoint(u16::from(a), u16::from(b)) as u8),
                4 => raw.wrapping_add(png_filter_predictor(a, b, c)),
                _ => return None,
            };
        }

        decode_scanline_to_rgba(
            &cur_row,
            width as usize,
            color_type,
            bit_depth,
            &palette,
            &trns,
            &mut rgba,
        )?;
        std::mem::swap(&mut prev_row, &mut cur_row);
    }

    Some((width, height, rgba))
}

#[inline]
fn png_filter_predictor(a: u8, b: u8, c: u8) -> u8 {
    let p = i32::from(a) + i32::from(b) - i32::from(c);
    let pa = (p - i32::from(a)).abs();
    let pb = (p - i32::from(b)).abs();
    let pc = (p - i32::from(c)).abs();
    if pa <= pb && pa <= pc {
        a
    } else if pb <= pc {
        b
    } else {
        c
    }
}

fn decode_scanline_to_rgba(
    row: &[u8],
    width: usize,
    color_type: u8,
    bit_depth: u8,
    palette: &[[u8; 3]],
    trns: &[u8],
    out: &mut Vec<u8>,
) -> Option<()> {
    match (color_type, bit_depth) {
        (6, 8) => {
            out.extend_from_slice(row.get(..width * 4)?);
        }
        (6, 16) => {
            for px in row.get(..width * 8)?.as_chunks::<8>().0 {
                out.extend_from_slice(&[px[0], px[2], px[4], px[6]]);
            }
        }
        (2, 8) => {
            let key = (trns.len() >= 6).then(|| [trns[1], trns[3], trns[5]]);
            for &rgb in row.get(..width * 3)?.as_chunks::<3>().0 {
                let a = if key == Some(rgb) { 0 } else { 255 };
                out.extend_from_slice(&[rgb[0], rgb[1], rgb[2], a]);
            }
        }
        (2, 16) => {
            for px in row.get(..width * 6)?.as_chunks::<6>().0 {
                out.extend_from_slice(&[px[0], px[2], px[4], 255]);
            }
        }
        (4, 8) => {
            for px in row.get(..width * 2)?.as_chunks::<2>().0 {
                out.extend_from_slice(&[px[0], px[0], px[0], px[1]]);
            }
        }
        (4, 16) => {
            for px in row.get(..width * 4)?.as_chunks::<4>().0 {
                out.extend_from_slice(&[px[0], px[0], px[0], px[2]]);
            }
        }
        (0, 8) => {
            let key = (trns.len() >= 2).then(|| trns[1]);
            for &g in row.get(..width)? {
                let a = if key == Some(g) { 0 } else { 255 };
                out.extend_from_slice(&[g, g, g, a]);
            }
        }
        (0, 16) => {
            for px in row.get(..width * 2)?.as_chunks::<2>().0 {
                out.extend_from_slice(&[px[0], px[0], px[0], 255]);
            }
        }
        (0, 1 | 2 | 4) => {
            let mask = (1u8 << bit_depth) - 1;
            let scale = 255 / mask;
            for x in 0..width {
                let bit_pos = x * usize::from(bit_depth);
                let byte = *row.get(bit_pos / 8)?;
                let shift = 8 - bit_depth - (bit_pos as u8 % 8);
                let g = ((byte >> shift) & mask) * scale;
                out.extend_from_slice(&[g, g, g, 255]);
            }
        }
        (3, 1 | 2 | 4 | 8) => {
            let mask = ((1u16 << bit_depth) - 1) as u8;
            for x in 0..width {
                let bit_pos = x * usize::from(bit_depth);
                let byte = *row.get(bit_pos / 8)?;
                let shift = 8 - bit_depth - (bit_pos as u8 % 8);
                let idx = usize::from((byte >> shift) & mask);
                let rgb = *palette.get(idx)?;
                let a = trns.get(idx).copied().unwrap_or(255);
                out.extend_from_slice(&[rgb[0], rgb[1], rgb[2], a]);
            }
        }
        _ => return None,
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn png_idat_zlib_bomb_aborts_at_scanline_byte_cap() {
        // Craft a 1x1 8-bit RGBA PNG (`5` scanline bytes expected) whose IDAT zlib
        // payload expands to 256 KiB.
        let bomb_raw = vec![0u8; 262_144];
        let idat_zlib = yazi::compress(
            &bomb_raw,
            yazi::Format::Zlib,
            yazi::CompressionLevel::BestSpeed,
        )
        .expect("compress synthetic PNG IDAT bomb");

        let mut png = Vec::new();
        png.extend_from_slice(&PNG_SIG);
        // IHDR: 1x1, 8-bit RGBA (color_type = 6)
        png.extend_from_slice(&13u32.to_be_bytes());
        png.extend_from_slice(b"IHDR");
        png.extend_from_slice(&1u32.to_be_bytes());
        png.extend_from_slice(&1u32.to_be_bytes());
        png.extend_from_slice(&[8, 6, 0, 0, 0]);
        png.extend_from_slice(&0u32.to_be_bytes()); // CRC (not read by decoder)
        // IDAT
        png.extend_from_slice(&(idat_zlib.len() as u32).to_be_bytes());
        png.extend_from_slice(b"IDAT");
        png.extend_from_slice(&idat_zlib);
        png.extend_from_slice(&0u32.to_be_bytes());
        // IEND
        png.extend_from_slice(&0u32.to_be_bytes());
        png.extend_from_slice(b"IEND");
        png.extend_from_slice(&0u32.to_be_bytes());

        assert!(
            decode_png_rgba(&png).is_none(),
            "PNG IDAT expanding past declared IHDR scanline bytes must abort"
        );
    }
}
