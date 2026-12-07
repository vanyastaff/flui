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

    let final_rgba = if dst_w == src_w && dst_h == src_h {
        src_rgba
    } else {
        resample_bilinear(&src_rgba, src_w, src_h, dst_w, dst_h)
    };

    GlyphImage::try_new(left, top, dst_w, dst_h, GlyphContent::Color, final_rgba).ok()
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

fn resample_bilinear(src: &[u8], src_w: u32, src_h: u32, dst_w: u32, dst_h: u32) -> Vec<u8> {
    let mut out = vec![0u8; (dst_w * dst_h * 4) as usize];
    let sx = (src_w as f32) / (dst_w as f32);
    let sy = (src_h as f32) / (dst_h as f32);
    let sample_premul = |x: u32, y: u32| -> [f32; 4] {
        let idx = ((y * src_w + x) * 4) as usize;
        let a = f32::from(src[idx + 3]) / 255.0;
        [
            (f32::from(src[idx]) / 255.0) * a,
            (f32::from(src[idx + 1]) / 255.0) * a,
            (f32::from(src[idx + 2]) / 255.0) * a,
            a,
        ]
    };

    for dy in 0..dst_h {
        let fy = ((dy as f32 + 0.5) * sy - 0.5).clamp(0.0, (src_h - 1) as f32);
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "clamped >= 0"
        )]
        let y0 = fy.floor() as u32;
        let y1 = (y0 + 1).min(src_h - 1);
        let wy = fy - y0 as f32;
        for dx in 0..dst_w {
            let fx = ((dx as f32 + 0.5) * sx - 0.5).clamp(0.0, (src_w - 1) as f32);
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "clamped >= 0"
            )]
            let x0 = fx.floor() as u32;
            let x1 = (x0 + 1).min(src_w - 1);
            let wx = fx - x0 as f32;

            let c00 = sample_premul(x0, y0);
            let c10 = sample_premul(x1, y0);
            let c01 = sample_premul(x0, y1);
            let c11 = sample_premul(x1, y1);

            let mut pm = [0.0_f32; 4];
            for k in 0..4 {
                let top = c00[k] + (c10[k] - c00[k]) * wx;
                let bot = c01[k] + (c11[k] - c01[k]) * wx;
                pm[k] = top + (bot - top) * wy;
            }
            let a = pm[3].clamp(0.0, 1.0);
            let (r, g, b) = if a > 1e-5 {
                (
                    (pm[0] / a).clamp(0.0, 1.0),
                    (pm[1] / a).clamp(0.0, 1.0),
                    (pm[2] / a).clamp(0.0, 1.0),
                )
            } else {
                (0.0, 0.0, 0.0)
            };
            let dst_idx = ((dy * dst_w + dx) * 4) as usize;
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "clamped [0, 255]"
            )]
            {
                out[dst_idx] = (r * 255.0).round() as u8;
                out[dst_idx + 1] = (g * 255.0).round() as u8;
                out[dst_idx + 2] = (b * 255.0).round() as u8;
                out[dst_idx + 3] = (a * 255.0).round() as u8;
            }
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
