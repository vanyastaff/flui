//! A decoded image reduced to the size its layout draws (ADR-0422 §3, §7):
//! the steps a reduction keeps, and the filter that reduces.

use fast_image_resize::{self as fir, FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer};
use image::RgbaImage;

use super::ImageDecodeError;

/// The steps within a halving, `2^(-i/4)` for `i` in `0..4`: each step is
/// `2^(-1/4)` of the one before, so a kept axis is at most about 19 % larger
/// than drawn, plus the pixel its ceiling rounds up. A whole halving is a
/// multiplication by one half, exact in `f64`, so a step at a power of two
/// of the source is exact on every target.
const STEPS_IN_A_HALVING: [f64; 4] = [
    1.0,
    0.840_896_415_253_714_5,
    std::f64::consts::FRAC_1_SQRT_2,
    0.594_603_557_501_360_5,
];

/// The pixels an axis of `source` pixels keeps when it is drawn over `drawn`
/// device pixels: the smallest `ceil(source × 2^(-k/4))`, `k ≥ 0`, that is at
/// least `drawn`; one pixel or more for a source of one pixel or more.
///
/// `drawn` at or past `source`, `+∞` or NaN keeps the source; zero, negative
/// or `-∞` keeps one pixel.
#[must_use]
pub fn decode_step(source: u32, drawn: f64) -> u32 {
    if drawn.is_nan() {
        return source;
    }
    let mut kept = source;
    // `source × 2^(-⌊k / 4⌋)`: the whole halvings of step `k`.
    let mut halved = f64::from(source);
    // A step of a source of one pixel or more is the ceiling of a positive
    // value, so never below one; 32 halvings take a `u32` axis to one pixel,
    // past which every step is one.
    for step in 1..=STEPS_IN_A_HALVING.len() * 32 {
        let within = step % STEPS_IN_A_HALVING.len();
        if within == 0 {
            halved *= 0.5;
        }
        let next = (halved * STEPS_IN_A_HALVING[within]).ceil();
        if next < drawn {
            break;
        }
        // `next` is at most `source` and at least one, so it fits.
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "next lies in 1..=source, a u32"
        )]
        {
            kept = next as u32;
        }
    }
    kept
}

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_step_is_the_smallest_power_of_the_fourth_root_of_a_half_that_covers() {
        // 400 × 2^(-8/4) = 100 exactly; 400 × 2^(-6/4) = 141.4 covers 133.3
        // where 400 × 2^(-7/4) = 118.9 does not.
        assert_eq!(decode_step(400, 100.0), 100);
        assert_eq!(decode_step(400, 133.3), 142);
        // The first step down: 400 × 2^(-1/4) = 336.4.
        assert_eq!(decode_step(400, 300.0), 337);
        assert_eq!(decode_step(400, 399.0), 400);
        assert_eq!(decode_step(2, 1.0), 1);
        assert_eq!(decode_step(1, 0.5), 1);
        assert_eq!(decode_step(400, -5.0), 1);
        assert_eq!(decode_step(400, f64::NEG_INFINITY), 1);
        assert_eq!(decode_step(300, 100.0), 107);
        assert_eq!(decode_step(400, 400.0), 400);
        assert_eq!(decode_step(400, 1e9), 400);
        assert_eq!(decode_step(400, f64::INFINITY), 400);
        assert_eq!(decode_step(400, f64::NAN), 400);
        assert_eq!(decode_step(400, 0.0), 1);
        assert_eq!(decode_step(0, 10.0), 0);
        assert_eq!(decode_step(u32::MAX, 1.0), 1);
    }
}
