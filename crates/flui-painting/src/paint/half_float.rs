//! IEEE 754 binary16 ("half float") channels, the storage of an
//! [`ImagePixels::Rgba16Float`](super::ImagePixels::Rgba16Float) image.

/// The largest finite half float.
#[cfg(any(feature = "decode", test))]
const MAX_FINITE: f32 = 65_504.0;

/// `value` as half-float bits, rounded to nearest with ties to even. A magnitude past
/// the largest finite half float (an infinity included) stores as `±65504`, and NaN as
/// a quiet NaN, so a stored channel is finite wherever its source was a number.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    reason = "bit fields of an f32 narrowed to the widths binary16 gives them"
)]
#[cfg(any(feature = "decode", test))]
pub(crate) fn encode(value: f32) -> u16 {
    let sign = ((value.to_bits() >> 16) & 0x8000) as u16;
    if value.is_nan() {
        return sign | 0x7E00;
    }
    let bits = value.abs().min(MAX_FINITE).to_bits();
    let mantissa = bits & 0x007F_FFFF;
    // The exponent rebiased from binary32's 127 to binary16's 15.
    let exponent = (bits >> 23) as i32 - 127 + 15;
    if exponent >= 1 {
        let truncated = ((exponent as u32) << 10) | (mantissa >> 13);
        let rest = mantissa & 0x1FFF;
        let round_up = rest > 0x1000 || (rest == 0x1000 && truncated & 1 == 1);
        // A carry out of the mantissa moves the exponent up, which is the rounded
        // value; the clamp to 65504 above keeps it short of infinity.
        return sign | (truncated + u32::from(round_up)) as u16;
    }
    if exponent < -10 {
        // Below half the smallest subnormal: rounds to zero.
        return sign;
    }
    // A binary16 subnormal counts units of 2^-24.
    let significand = mantissa | 0x0080_0000;
    let shift = (14 - exponent) as u32;
    let truncated = significand >> shift;
    let rest = significand & ((1 << shift) - 1);
    let halfway = 1 << (shift - 1);
    let round_up = rest > halfway || (rest == halfway && truncated & 1 == 1);
    sign | (truncated + u32::from(round_up)) as u16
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
