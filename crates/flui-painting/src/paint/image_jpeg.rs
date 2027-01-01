//! A JPEG decoded by `zune-jpeg` straight into RGBA8, where `image` decodes RGB and an
//! RGBA copy follows.

use zune_jpeg::JpegDecoder;
use zune_jpeg::errors::DecodeErrors;
use zune_jpeg::zune_core::bytestream::ZCursor;
use zune_jpeg::zune_core::colorspace::ColorSpace;
use zune_jpeg::zune_core::options::DecoderOptions;

use super::ImageDecodeError;
use super::image_decode::DecodedSource;
use super::image_orientation::Turn;

/// The JPEG `bytes` hold, bounded by `limit` before any pixel is decoded, or `None` for
/// one whose components are neither `YCbCr` nor grey, which decodes through `image`:
/// `zune-jpeg` 0.5 writes four-component images into RGBA rows at the RGB stride.
pub(super) fn decode(bytes: &[u8], limit: u64) -> Option<Result<DecodedSource, ImageDecodeError>> {
    // The leniency `image` decodes a JPEG with, and no bound on a side: `limit` is the
    // bound.
    let options = DecoderOptions::default()
        .set_strict_mode(false)
        .set_max_width(usize::MAX)
        .set_max_height(usize::MAX)
        .jpeg_set_out_colorspace(ColorSpace::RGBA);
    let mut decoder = JpegDecoder::new_with_options(ZCursor::new(bytes), options);
    if let Err(error) = decoder.decode_headers() {
        return Some(Err(malformed(&error)));
    }
    matches!(
        decoder.input_colorspace(),
        Some(ColorSpace::YCbCr | ColorSpace::Luma)
    )
    .then(|| decode_rgba(decoder, limit))
}

/// The image of `decoder`, whose headers are read and whose output is RGBA.
fn decode_rgba(
    mut decoder: JpegDecoder<ZCursor<&[u8]>>,
    limit: u64,
) -> Result<DecodedSource, ImageDecodeError> {
    let (width, height) = decoder
        .info()
        .map(|info| (u32::from(info.width), u32::from(info.height)))
        .ok_or_else(|| ImageDecodeError::Malformed("a JPEG without a size".to_owned()))?;
    // Two 16-bit sides fit.
    let requested = u64::from(width) * u64::from(height) * 4;
    let length = usize::try_from(requested)
        .ok()
        .filter(|_| requested <= limit)
        .ok_or(ImageDecodeError::TooLarge { requested, limit })?;
    let mut rgba = vec![0; length];
    decoder
        .decode_into(&mut rgba)
        .map_err(|error| malformed(&error))?;
    // `zune-jpeg` writes the rows in order and fills those a cut file lacks with 128, alpha
    // included.
    for pixel in rgba.as_chunks_mut::<4>().0.iter_mut().rev() {
        if pixel[3] == u8::MAX {
            break;
        }
        pixel[3] = u8::MAX;
    }
    let image = image::RgbaImage::from_raw(width, height, rgba)
        .ok_or_else(|| ImageDecodeError::Malformed("a JPEG of another size".to_owned()))?;
    Ok(DecodedSource {
        image: image::DynamicImage::ImageRgba8(image),
        translucent: false,
        profile: decoder.icc_profile(),
        cicp: None,
        turn: decoder.exif().map_or_default(|exif| Turn::of_exif(exif)),
    })
}

fn malformed(error: &DecodeErrors) -> ImageDecodeError {
    ImageDecodeError::Malformed(error.to_string())
}
