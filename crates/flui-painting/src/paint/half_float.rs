//! IEEE 754 binary16 ("half float") channels, the storage of an
//! [`ImagePixels::Rgba16Float`](super::ImagePixels::Rgba16Float) image.

/// The largest finite half float.
#[cfg(any(feature = "decode", test))]
const MAX_FINITE: f32 = 65_504.0;

/// `value` as half-float bits, rounded to nearest with ties to even. A magnitude past
/// the largest finite half float (an infinity included) stores as `±65504`, and NaN as
/// a quiet NaN, so a stored channel is finite wherever its source was a number.
///
/// It takes no branch, so a loop over it runs a vector of channels at a time.
#[cfg(any(feature = "decode", test))]
#[inline]
#[expect(
    clippy::cast_possible_truncation,
    reason = "the sign and the fifteen bits below it"
)]
pub(crate) fn encode(value: f32) -> u16 {
    /// The bits of the smallest normal half float, `2^-14`.
    const SMALLEST_NORMAL: u32 = 0x3880_0000;
    let bits = value.to_bits();
    let sign = (bits >> 16) & 0x8000;
    let magnitude = f32::from_bits(bits & 0x7FFF_FFFF);
    // False for a NaN too, which the last line answers.
    let clamped = if magnitude < MAX_FINITE {
        magnitude
    } else {
        MAX_FINITE
    };
    // A subnormal counts units of 2^-24, the last bit of a float in 0.5..1: the addition
    // rounds to them.
    let subnormal = (clamped + 0.5).to_bits() - 0.5_f32.to_bits();
    // The exponent rebiased from binary32's 127 to binary16's 15, and half a step added
    // to the mantissa, less one bit where the step is even: a tie then carries only out
    // of an odd one. The clamp keeps the carry short of infinity.
    let odd = (clamped.to_bits() >> 13) & 1;
    let normal = clamped
        .to_bits()
        .wrapping_sub((127 - 15) << 23)
        .wrapping_add(0x0FFF + odd)
        >> 13;
    let finite = if clamped.to_bits() < SMALLEST_NORMAL {
        subnormal
    } else {
        normal
    };
    let stored = if value.is_nan() { 0x7E00 } else { finite };
    (sign | stored) as u16
}

/// The value `bits` holds as a half float.
pub(crate) fn decode(bits: u16) -> f32 {
    let sign = u32::from(bits & 0x8000) << 16;
    let exponent = u32::from(bits >> 10) & 0x1F;
    let mantissa = u32::from(bits & 0x03FF);
    let magnitude = match exponent {
        // A subnormal: the mantissa counts units of 2^-24, exact in f32.
        0 => f32::from(bits & 0x03FF) * f32::from_bits(0x3380_0000),
        0x1F if mantissa == 0 => f32::INFINITY,
        0x1F => f32::NAN,
        _ => f32::from_bits(((exponent + 127 - 15) << 23) | (mantissa << 13)),
    };
    f32::from_bits(magnitude.to_bits() | sign)
}

#[cfg(test)]
mod tests {
    use super::{decode, encode};

    #[test]
    fn half_floats_round_to_nearest_even_and_stay_finite() {
        for (value, bits) in [
            (0.0_f32, 0x0000_u16),
            (-0.0, 0x8000),
            (1.0, 0x3C00),
            (-2.0, 0xC000),
            (0.5, 0x3800),
            (65_504.0, 0x7BFF),
            (f32::INFINITY, 0x7BFF),
            (1.0e9, 0x7BFF),
            (f32::NEG_INFINITY, 0xFBFF),
            // The smallest subnormal, 2^-24, and the largest, 1023 * 2^-24.
            (5.960_464_5e-8, 0x0001),
            (6.097_555e-5, 0x03FF),
            // The smallest normal, 2^-14.
            (6.103_515_6e-5, 0x0400),
            // Exactly half the smallest subnormal ties to even (zero); just above
            // it rounds up.
            (2.980_232_2e-8, 0x0000),
            (2.980_233e-8, 0x0001),
            // 1 + 2^-11 ties to even (1.0); 1 + 3 * 2^-11 ties up to 1 + 2^-9.
            (1.000_488_3, 0x3C00),
            (1.001_464_8, 0x3C02),
        ] {
            assert_eq!(encode(value), bits, "{value:e}");
        }
        assert!(decode(encode(f32::NAN)).is_nan());
        for bits in (0..=0x7BFF_u16).chain(0x8000..=0xFBFF) {
            assert_eq!(encode(decode(bits)), bits, "{bits:#06x} round-trips");
        }
    }
}
