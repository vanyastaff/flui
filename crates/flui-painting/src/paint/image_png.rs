//! A PNG decoded by `png` directly (ADR-0477 §1), which reads the `cICP` chunk
//! `image` does not expose, with its `iCCP` profile inflated under the profile's own
//! bound rather than the decode's.

use std::io::Cursor;

use super::ImageDecodeError;
use super::image_hdr::Cicp;
use super::image_orientation::Turn;
use super::image_profile::inflate_profile;

/// The eight bytes every PNG opens with.
const PNG_SIGNATURE: [u8; 8] = *b"\x89PNG\r\n\x1a\n";

/// A PNG decoded at its own size and depth, with what names its colour.
pub(super) struct DecodedPng {
    pub(super) image: image::DynamicImage,
    /// The `iCCP` profile, inflated.
    pub(super) profile: Option<Vec<u8>>,
    /// The `cICP` code points.
    pub(super) cicp: Option<Cicp>,
    /// The turn the `eXIf` chunk before the pixels asks for.
    pub(super) turn: Turn,
}

/// Whether `bytes` open as a PNG.
pub(super) fn is_png(bytes: &[u8]) -> bool {
    bytes.starts_with(&PNG_SIGNATURE)
}

/// The PNG `bytes` hold, at its own size and depth (palettes and depths below eight
/// bits expanded, a transparent colour made alpha), bounded by `limit` before any
/// pixel is decoded: the larger of the buffer at its own depth and its RGBA8 copy.
pub(super) fn decode(bytes: &[u8], limit: u64) -> Result<DecodedPng, ImageDecodeError> {
    let malformed = |error: png::DecodingError| match error {
        png::DecodingError::LimitsExceeded => ImageDecodeError::TooLarge {
            requested: u64::MAX,
            limit,
        },
        error => ImageDecodeError::Malformed(error.to_string()),
    };
    let profile = iccp_chunk(bytes).and_then(inflate_profile);
    let mut decoder = png::Decoder::new_with_limits(
        Cursor::new(bytes),
        png::Limits {
            bytes: usize::try_from(limit).unwrap_or(usize::MAX),
        },
    );
    decoder.set_transformations(png::Transformations::EXPAND);
    // Read above under the profile's own bound (`inflate_profile`); `png` would
    // inflate it under the decode's.
    decoder.set_ignore_iccp_chunk(true);
    decoder.set_ignore_text_chunk(true);
    let mut reader = decoder.read_info().map_err(malformed)?;
    let (width, height) = reader.info().size();
    let cicp = reader
        .info()
        .coding_independent_code_points
        .map(|points| Cicp {
            primaries: points.color_primaries,
            transfer: points.transfer_function,
            matrix: points.matrix_coefficients,
            full_range: points.is_video_full_range_image,
        });
    let turn = reader
        .info()
        .exif_metadata
        .as_deref()
        .map_or_default(Turn::of_exif);
    // `u32::MAX² × 4` does not fit in a u64: it saturates.
    let rgba8 = u64::from(width)
        .checked_mul(u64::from(height))
        .and_then(|pixels| pixels.checked_mul(4))
        .unwrap_or(u64::MAX);
    let own = reader
        .output_buffer_size()
        .and_then(|bytes| u64::try_from(bytes).ok())
        .unwrap_or(u64::MAX);
    let requested = rgba8.max(own);
    let length = usize::try_from(own)
        .ok()
        .filter(|_| requested <= limit)
        .ok_or(ImageDecodeError::TooLarge { requested, limit })?;
    let (color, depth) = reader.output_color_type();
    let image = if depth == png::BitDepth::Sixteen {
        // One block of samples, filled as bytes and turned to native order in place.
        let mut samples = vec![0_u16; length / 2];
        reader
            .next_frame(bytemuck::cast_slice_mut(&mut samples))
            .map_err(malformed)?;
        for sample in &mut samples {
            *sample = u16::from_be(*sample);
        }
        sixteen_bit(color, width, height, samples)
    } else {
        let mut samples = vec![0_u8; length];
        reader.next_frame(&mut samples).map_err(malformed)?;
        eight_bit(color, width, height, samples)
    }
    .ok_or_else(|| ImageDecodeError::Malformed(format!("a PNG of colour type {color:?}")))?;
    Ok(DecodedPng {
        image,
        profile,
        cicp,
        turn,
    })
}

/// Eight-bit samples of `color` as an image, or `None` for a colour type the
/// expansion leaves none of.
fn eight_bit(
    color: png::ColorType,
    width: u32,
    height: u32,
    samples: Vec<u8>,
) -> Option<image::DynamicImage> {
    use image::DynamicImage as Image;
    Some(match color {
        png::ColorType::Grayscale => {
            Image::ImageLuma8(image::ImageBuffer::from_raw(width, height, samples)?)
        }
        png::ColorType::GrayscaleAlpha => {
            Image::ImageLumaA8(image::ImageBuffer::from_raw(width, height, samples)?)
        }
        png::ColorType::Rgb => {
            Image::ImageRgb8(image::ImageBuffer::from_raw(width, height, samples)?)
        }
        png::ColorType::Rgba => {
            Image::ImageRgba8(image::ImageBuffer::from_raw(width, height, samples)?)
        }
        png::ColorType::Indexed => return None,
    })
}

/// Sixteen-bit samples of `color` as an image, or `None` for a colour type the
/// expansion leaves none of.
fn sixteen_bit(
    color: png::ColorType,
    width: u32,
    height: u32,
    samples: Vec<u16>,
) -> Option<image::DynamicImage> {
    use image::DynamicImage as Image;
    Some(match color {
        png::ColorType::Grayscale => {
            Image::ImageLuma16(image::ImageBuffer::from_raw(width, height, samples)?)
        }
        png::ColorType::GrayscaleAlpha => {
            Image::ImageLumaA16(image::ImageBuffer::from_raw(width, height, samples)?)
        }
        png::ColorType::Rgb => {
            Image::ImageRgb16(image::ImageBuffer::from_raw(width, height, samples)?)
        }
        png::ColorType::Rgba => {
            Image::ImageRgba16(image::ImageBuffer::from_raw(width, height, samples)?)
        }
        png::ColorType::Indexed => return None,
    })
}

/// The body of the `iCCP` chunk before the first `IDAT`, where the PNG standard
/// places it; `None` without one, or when a chunk's length runs past the bytes.
fn iccp_chunk(bytes: &[u8]) -> Option<&[u8]> {
    let mut rest = bytes.get(PNG_SIGNATURE.len()..)?;
    loop {
        let length = usize::try_from(u32::from_be_bytes(rest.get(..4)?.try_into().ok()?)).ok()?;
        let kind = rest.get(4..8)?;
        // The body and the four bytes of its CRC.
        let end = length.checked_add(8)?;
        let body = rest.get(8..end)?;
        match kind {
            b"iCCP" => return Some(body),
            b"IDAT" | b"IEND" => return None,
            _ => rest = rest.get(end.checked_add(4)?..)?,
        }
    }
}
