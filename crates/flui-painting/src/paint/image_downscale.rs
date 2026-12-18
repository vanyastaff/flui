//! A decoded image reduced to the size its layout draws (ADR-0422 §7): the
//! filter that reduces.

use fast_image_resize::{self as fir, FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer};
use image::{ImageBuffer, Rgba, RgbaImage};

use super::ImageDecodeError;

/// 16-bit RGBA samples, as a 16-bit PNG decodes.
pub(super) type Rgba16Image = ImageBuffer<Rgba<u16>, Vec<u16>>;

/// `rgba` reduced to `target` pixels, each axis at most the source's, in
/// premultiplied alpha when `translucent`, so a transparent pixel's colour
/// weighs nothing: a box filter where both axes halve or more, and a
/// triangle filter whose support widens with the ratio where either axis
/// keeps more than half, where a box aliases.
///
/// `fast_image_resize` filters in fixed point over `u8` with one transient
/// buffer of at most the source's size, where `image::imageops` sums a
/// block in `u32` (it overflows past 16.8 million pixels a block) and
/// filters through an `f32` buffer of four times the source.
pub(super) fn downscale(
    rgba: RgbaImage,
    translucent: bool,
    target: (u32, u32),
) -> Result<RgbaImage, ImageDecodeError> {
    let (width, height) = rgba.dimensions();
    let mut samples = rgba.into_raw();
    let reduced = reduce(
        (width, height),
        &mut samples,
        PixelType::U8x4,
        translucent,
        target,
    )?;
    RgbaImage::from_raw(target.0, target.1, reduced)
        .ok_or_else(|| malformed(&"the reduced buffer does not match its size"))
}

/// [`downscale`] over 16-bit samples, which keep their depth through the filter:
/// a PQ or HLG source reduced through 8 bits would band its curve.
pub(super) fn downscale16(
    rgba: Rgba16Image,
    translucent: bool,
    target: (u32, u32),
) -> Result<Rgba16Image, ImageDecodeError> {
    let (width, height) = rgba.dimensions();
    let mut samples = rgba.into_raw();
    let reduced = reduce(
        (width, height),
        bytemuck::cast_slice_mut(&mut samples),
        PixelType::U16x4,
        translucent,
        target,
    )?;
    let words: Vec<u16> = reduced
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&bytes| u16::from_ne_bytes(bytes))
        .collect();
    Rgba16Image::from_raw(target.0, target.1, words)
        .ok_or_else(|| malformed(&"the reduced buffer does not match its size"))
}

/// The `size` pixels of `samples`, of `pixel_type`, reduced to `target` as
/// [`downscale`] describes, as the reduced image's bytes.
fn reduce(
    size: (u32, u32),
    samples: &mut [u8],
    pixel_type: PixelType,
    translucent: bool,
    target: (u32, u32),
) -> Result<Vec<u8>, ImageDecodeError> {
    let (width, height) = size;
    let source = fir::images::Image::from_slice_u8(width, height, samples, pixel_type)
        .map_err(|error| malformed(&error))?;
    let mut reduced = fir::images::Image::new(target.0, target.1, pixel_type);
    let halves = target.0.saturating_mul(2) <= width && target.1.saturating_mul(2) <= height;
    let filter = if halves {
        FilterType::Box
    } else {
        FilterType::Bilinear
    };
    let options = ResizeOptions::new()
        .resize_alg(ResizeAlg::Convolution(filter))
        .use_alpha(translucent);
    Resizer::new()
        .resize(&source, &mut reduced, &options)
        .map_err(|error| malformed(&error))?;
    Ok(reduced.into_vec())
}

/// A failure of the filter, as a decode reports it.
fn malformed(error: &dyn std::fmt::Display) -> ImageDecodeError {
    ImageDecodeError::Malformed(error.to_string())
}
