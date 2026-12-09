//! A decoded image reduced to the size its layout draws (ADR-0422 §7): the
//! filter that reduces.

use fast_image_resize::{self as fir, FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer};
use image::RgbaImage;

use super::ImageDecodeError;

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
    let malformed = |error: &dyn std::fmt::Display| ImageDecodeError::Malformed(error.to_string());
    let (width, height) = rgba.dimensions();
    let source = fir::images::Image::from_vec_u8(width, height, rgba.into_raw(), PixelType::U8x4)
        .map_err(|error| malformed(&error))?;
    let mut reduced = fir::images::Image::new(target.0, target.1, PixelType::U8x4);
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
    RgbaImage::from_raw(target.0, target.1, reduced.into_vec())
        .ok_or_else(|| malformed(&"the reduced buffer does not match its size"))
}
