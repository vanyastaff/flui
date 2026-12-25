//! Writing the rows of a decoded image into its texture, and what its alpha says of them.

use flui_painting::paint::ImagePixels;
use wgpu::{
    Extent3d, Origin3d, Queue, TexelCopyBufferLayout, TexelCopyTextureInfo, Texture, TextureAspect,
};

use super::TexelAlpha;

/// The bytes of rows made at a time: they fit a core's second cache, so rows that are written
/// are read by the copy into the queue while they are there, and a large image takes no
/// second allocation of its size.
const BAND_BYTES: usize = 256 * 1024;

/// Writes the rows of level zero of `texture`, `width` texels of `bytes_per_pixel` each, a band
/// at a time. `append` puts row `row` at the end of what it is given.
pub(super) fn write_in_bands(
    queue: &Queue,
    texture: &Texture,
    bytes_per_pixel: usize,
    mut append: impl FnMut(u32, &mut Vec<u8>),
) {
    let (width, height) = (texture.width(), texture.height());
    let row_bytes = width as usize * bytes_per_pixel;
    // At least one row, however long.
    let rows = u32::try_from((BAND_BYTES / row_bytes.max(1)).max(1)).unwrap_or(u32::MAX);
    let mut band = Vec::with_capacity(rows.min(height) as usize * row_bytes);
    let mut top = 0;
    while top < height {
        let taken = rows.min(height - top);
        band.clear();
        for row in top..top + taken {
            append(row, &mut band);
        }
        debug_assert_eq!(band.len(), taken as usize * row_bytes);
        queue.write_texture(
            TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: Origin3d { x: 0, y: top, z: 0 },
                aspect: TextureAspect::All,
            },
            &band,
            TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: u32::try_from(row_bytes).ok(),
                rows_per_image: Some(taken),
            },
            Extent3d {
                width,
                height: taken,
                depth_or_array_layers: 1,
            },
        );
        top += taken;
    }
}

/// Writes an image of `width` by `height` texels, `data` as it is, into level zero of `texture`,
/// and its last column and row over the texels past it. The image goes to the queue in one piece,
/// since nothing in it is made anew; `write_in_bands` would copy it once more.
pub(super) fn write_with_repeats(
    queue: &Queue,
    texture: &Texture,
    bytes_per_pixel: usize,
    data: &[u8],
    [width, height]: [u32; 2],
) {
    let write = |[x, y]: [u32; 2], [across, down]: [u32; 2], texels: &[u8]| {
        queue.write_texture(
            TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: Origin3d { x, y, z: 0 },
                aspect: TextureAspect::All,
            },
            texels,
            TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: u32::try_from(across as usize * bytes_per_pixel).ok(),
                rows_per_image: Some(down),
            },
            Extent3d {
                width: across,
                height: down,
                depth_or_array_layers: 1,
            },
        );
    };
    write([0, 0], [width, height], data);
    let past = [texture.width() - width, texture.height() - height];
    let rows = data.chunks_exact(width as usize * bytes_per_pixel);
    let mut strip = Vec::new();
    if past[0] > 0 {
        for row in rows.clone() {
            let last = &row[row.len() - bytes_per_pixel..];
            append_row(&mut strip, last, bytes_per_pixel, [0, past[0] as usize - 1]);
        }
        write([width, 0], [past[0], height], &strip);
    }
    if past[1] > 0
        && let Some(last) = rows.last()
    {
        strip.clear();
        for _ in 0..past[1] {
            append_row(&mut strip, last, bytes_per_pixel, [0, past[0] as usize]);
        }
        write([0, height], [texture.width(), past[1]], &strip);
    }
}

/// Puts `row`, of texels of `bytes_per_pixel`, at the end of `band` with its first texel repeated
/// `before` times ahead of it and its last `after` times behind.
pub(super) fn append_row(
    band: &mut Vec<u8>,
    row: &[u8],
    bytes_per_pixel: usize,
    [before, after]: [usize; 2],
) {
    for _ in 0..before {
        band.extend_from_slice(&row[..bytes_per_pixel]);
    }
    band.extend_from_slice(row);
    for _ in 0..after {
        band.extend_from_slice(&row[row.len() - bytes_per_pixel..]);
    }
}

/// The alpha of an image's `bytes`, stored as `pixels`, once they are uploaded: they are
/// premultiplied where `premultiply` asks and one of them is translucent, and any others stay
/// as they are.
pub(super) fn alpha_uploaded(pixels: ImagePixels, bytes: &[u8], premultiply: bool) -> TexelAlpha {
    TexelAlpha::uploaded(opaque_pixels(pixels, bytes), premultiply)
}

/// Multiplies the colour of each of `texels`, stored as `pixels`, by its alpha.
pub(super) fn premultiply(pixels: ImagePixels, texels: &mut [u8]) {
    match pixels {
        ImagePixels::Rgba8 => premultiply_rgba8(texels),
        ImagePixels::Rgba16Float => premultiply_rgba16f(texels),
        _ => debug_assert!(
            false,
            "BUG: {pixels:?} pixels are refused before they are read"
        ),
    }
}

/// Multiplies the colour of each texel of half floats by its alpha, rounded to the nearest half,
/// ties to even; infinities and the halves too small to be normal pass through as they are under
/// an alpha of one. A half is a float of the same bits but for the offset of its exponent, which
/// a product with a power of two moves: no branch, not even a check for an overflow that cannot
/// come, so the compiler takes a vector at once.
fn premultiply_rgba16f(texels: &mut [u8]) {
    const RUN: usize = 16;
    let (runs, rest) = texels.as_chunks_mut::<{ RUN * 8 }>();
    let of_run = |run: &mut [u8; RUN * 8]| {
        /// `2^112`, between the exponents' offsets of a half and of a float.
        const WIDER: f32 = f32::from_bits(0x7780_0000);
        const NARROWER: f32 = f32::from_bits(0x0780_0000);
        let halves = run.as_chunks_mut::<2>().0;
        let mut channels = [0_u32; RUN * 4];
        for (channel, half) in channels.iter_mut().zip(&*halves) {
            *channel = u32::from(u16::from_le_bytes(*half));
        }
        let wide = |half: u32| f32::from_bits((half & 0x7FFF) << 13) * WIDER;
        let mut factors = [0.0_f32; RUN * 4];
        for (factors, texel) in factors
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(channels.as_chunks::<4>().0)
        {
            let alpha = wide(texel[3]);
            *factors = [alpha, alpha, alpha, 1.0];
        }
        for (channel, factor) in channels.iter_mut().zip(&factors) {
            let product = (wide(*channel) * factor * NARROWER).to_bits();
            let rounded = product
                .wrapping_add(0x0FFF)
                .wrapping_add((product >> 13) & 1)
                >> 13;
            *channel = (*channel & 0x8000) | rounded;
        }
        for (half, channel) in halves.iter_mut().zip(&channels) {
            *half = (*channel as u16).to_le_bytes();
        }
    };
    runs.iter_mut().for_each(of_run);
    if !rest.is_empty() {
        let mut last = [0; RUN * 8];
        last[..rest.len()].copy_from_slice(rest);
        of_run(&mut last);
        rest.copy_from_slice(&last[..rest.len()]);
    }
}

/// Multiplies the colour of each `RGBA8` texel by its alpha, rounded to the nearest code. Two
/// channels share a word, sixteen bits each, which no product of two bytes overflows: the
/// compiler then takes a vector of texels at once. The operations wrap, though none ever does: a
/// check for it, which a development build makes, would take them one by one.
fn premultiply_rgba8(texels: &mut [u8]) {
    const PAIR: u32 = 0x00FF_00FF;
    for texel in texels.as_chunks_mut::<4>().0 {
        let word = u32::from_le_bytes(*texel);
        let alpha = word >> 24;
        // `product / 255`, rounded, for every product of two bytes.
        let scaled = |pair: u32| {
            let product = pair.wrapping_mul(alpha).wrapping_add(0x0080_0080);
            (product.wrapping_add((product >> 8) & PAIR) >> 8) & PAIR
        };
        let red_blue = scaled(word & PAIR);
        // 255 in the alpha's place, so that its product is the alpha itself.
        let green_alpha = scaled((word >> 8) & 0xFF | 0x00FF_0000);
        *texel = (red_blue | (green_alpha << 8)).to_le_bytes();
    }
}

/// Whether every one of `bytes`' texels, stored as `pixels`, is opaque. It reads each byte
/// once, as the upload beside it does, and stops at the first run of texels that holds a
/// translucent one.
pub(super) fn opaque_pixels(pixels: ImagePixels, bytes: &[u8]) -> bool {
    /// The texels folded without a branch between two looks at the result.
    const RUN: usize = 1024;
    match pixels {
        // Whole words are folded and their alpha is looked at once a run: a vector of bytes
        // picked out of a vector of texels takes three times as long.
        ImagePixels::Rgba8 => bytes.as_chunks::<4>().0.chunks(RUN).all(|run| {
            let all = run
                .iter()
                .fold(u32::MAX, |all, texel| all & u32::from_le_bytes(*texel));
            all >> 24 == 0xFF
        }),
        ImagePixels::Rgba16Float => bytes.as_chunks::<8>().0.chunks(RUN).all(|run| {
            // `1.0` as an IEEE half.
            run.iter().fold(0, |off, texel| {
                off | (u16::from_le_bytes([texel[6], texel[7]]) ^ 0x3C00)
            }) == 0
        }),
        _ => false,
    }
}
