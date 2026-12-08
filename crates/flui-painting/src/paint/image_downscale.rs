//! A decoded image reduced to the size its layout draws (ADR-0422 §3, §7):
//! the steps a reduction keeps, and the filter that reduces.

use image::imageops::{self, FilterType};
use image::{DynamicImage, RgbaImage};

/// The steps per halving: each step is `2^(-1/4)` of the one before, so a
/// kept axis is at most about 19 % larger than drawn.
const STEPS_PER_HALVING: i32 = 4;

/// The pixels an axis of `source` pixels keeps when it is drawn over `drawn`
/// device pixels: the smallest `ceil(source × 2^(-k/4))`, `k ≥ 0`, that is at
/// least `drawn`, and never less than one.
///
/// `drawn` past `source`, infinite or NaN keeps the source.
#[must_use]
pub fn decode_step(source: u32, drawn: f64) -> u32 {
    if drawn.is_nan() {
        return source;
    }
    let mut kept = source;
    // A step is the ceiling of a positive value, so never below one; at
    // most 4 × 32 steps take a `u32` axis to one pixel, past which every
    // step is one.
    for step in 1..=STEPS_PER_HALVING * 32 {
        let next =
            (f64::from(source) * (-f64::from(step) / f64::from(STEPS_PER_HALVING)).exp2()).ceil();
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

/// `decoded` reduced to `target` pixels, each axis at most the source's, in
/// premultiplied alpha so a transparent neighbour darkens no edge: a block
/// average where both axes halve or more, and a triangle filter whose support
/// widens with the ratio where either axis keeps more than half, which block
/// averaging aliases.
pub(super) fn downscale(decoded: DynamicImage, target: (u32, u32)) -> RgbaImage {
    let translucent = decoded.color().has_alpha();
    let mut rgba = decoded.into_rgba8();
    if translucent {
        premultiply(&mut rgba);
    }
    let (width, height) = rgba.dimensions();
    let halves = target.0.saturating_mul(2) <= width && target.1.saturating_mul(2) <= height;
    let mut reduced = if halves {
        imageops::thumbnail(&rgba, target.0, target.1)
    } else {
        imageops::resize(&rgba, target.0, target.1, FilterType::Triangle)
    };
    if translucent {
        unpremultiply(&mut reduced);
    }
    reduced
}

fn premultiply(rgba: &mut RgbaImage) {
    for pixel in rgba.pixels_mut() {
        let alpha = u16::from(pixel[3]);
        for channel in &mut pixel.0[..3] {
            // `channel × alpha / 255`, rounded; at most 255.
            let product = u16::from(*channel) * alpha + 127;
            *channel = u8::try_from(product / 255).unwrap_or(u8::MAX);
        }
    }
}

fn unpremultiply(rgba: &mut RgbaImage) {
    for pixel in rgba.pixels_mut() {
        let alpha = u16::from(pixel[3]);
        // A pixel no source alpha reached holds premultiplied zeros already.
        if alpha == 0 {
            continue;
        }
        for channel in &mut pixel.0[..3] {
            // A filtered premultiplied channel can exceed its alpha by
            // rounding; it saturates at 255.
            let straight = (u16::from(*channel) * 255 + alpha / 2) / alpha;
            *channel = u8::try_from(straight).unwrap_or(u8::MAX);
        }
    }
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
