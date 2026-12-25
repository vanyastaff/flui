//! A decoded image's straight RGBA pixels carried into the working encoding: linear
//! light in sRGB's primaries, encoded as sRGB bytes or as extended-range half floats.
//!
//! A photo is tens of millions of channels, so nothing here calls a power function a
//! channel. Pixels go [`BLOCK`] at a time through one plane a channel, which stay in the
//! first cache:
//!
//! 1. [`Linear`] reads each channel's light from a table over the source's codes and
//!    mixes the three planes by a matrix.
//! 2. [`SrgbCodes`] answers a byte by one look and one comparison, exactly as rounding
//!    [`linear_to_srgb`] does; [`SrgbCurve`] answers a float by one look and one line.

use std::sync::LazyLock;

use crate::styling::{linear_to_srgb, srgb_to_linear};
use flui_foundation::half_float;

/// The pixels converted at a time.
pub(super) const BLOCK: usize = 256;

/// One block's red, green and blue.
pub(super) type Planes = [[f32; BLOCK]; 3];

/// How far past `0.0..=1.0` a converted channel may land and still store as RGBA8,
/// clipped: half a code step.
pub(super) const RGBA8_TOLERANCE: f32 = 1.0 / 510.0;

/// Of how many blocks one is looked at for a colour outside sRGB before any is written.
const PROBED: usize = 16;

/// A channel as a decoder stores it, `0` to the type's largest value over `0.0..=1.0`.
pub(super) trait Sample: Copy + Default + Send + Sync + 'static {
    /// How many values a channel takes.
    const CODES: usize;

    /// The sample of a code below [`CODES`](Self::CODES).
    fn from_code(code: usize) -> Self;

    /// This sample's code.
    fn code(self) -> usize;

    /// This sample over the largest one.
    fn unit(self) -> f32;

    /// This sample as the nearest byte.
    fn byte(self) -> u8;
}

impl Sample for u8 {
    const CODES: usize = 1 << 8;

    #[expect(clippy::cast_possible_truncation, reason = "a code below `CODES`")]
    fn from_code(code: usize) -> Self {
        code as Self
    }

    fn code(self) -> usize {
        usize::from(self)
    }

    fn unit(self) -> f32 {
        f32::from(self) / 255.0
    }

    fn byte(self) -> u8 {
        self
    }
}

impl Sample for u16 {
    const CODES: usize = 1 << 16;

    #[expect(clippy::cast_possible_truncation, reason = "a code below `CODES`")]
    fn from_code(code: usize) -> Self {
        code as Self
    }

    fn code(self) -> usize {
        usize::from(self)
    }

    fn unit(self) -> f32 {
        f32::from(self) / 65_535.0
    }

    #[expect(
        clippy::cast_possible_truncation,
        reason = "65535 over 257 is 255, the largest quotient"
    )]
    fn byte(self) -> u8 {
        ((u32::from(self) + 128) / 257) as u8
    }
}

/// A conversion into linear light that takes each channel through a curve of its own and
/// then mixes the three: what a matrix profile, a grey one and PQ do.
pub(super) struct Linear {
    /// The light of each code, for red, green and blue.
    curves: [Box<[f32]>; 3],
    /// The rows that mix the channels' light into red, green and blue.
    matrix: [[f32; 3]; 3],
    /// Added to each mixed channel.
    offset: [f32; 3],
}

impl Linear {
    /// The curves `light` answers over the codes of `S`, mixed by `matrix`.
    pub(super) fn of_curve<S: Sample>(light: impl Fn(f32) -> f32, matrix: [[f32; 3]; 3]) -> Self {
        let curve: Box<[f32]> = (0..S::CODES)
            .map(|code| light(S::from_code(code).unit()))
            .collect();
        Self {
            curves: [curve.clone(), curve.clone(), curve],
            matrix,
            offset: [0.0; 3],
        }
    }

    /// `convert`, which writes the linear RGBA of straight RGBA pixels, as curves and a
    /// matrix: read off one ramp a channel, the others at zero.
    ///
    /// It holds for a conversion whose channels do not act on each other before they are
    /// mixed; [`agrees`](Self::agrees) tells one that does.
    pub(super) fn of_ramps<S: Sample, E>(
        mut convert: impl FnMut(&[f32], &mut [f32]) -> Result<(), E>,
    ) -> Result<Self, E> {
        let mut offset = [0.0; 4];
        convert(&[0.0, 0.0, 0.0, 1.0], &mut offset)?;
        let offset = [offset[0], offset[1], offset[2]];
        let mut matrix = [[0.0; 3]; 3];
        let mut ramp = vec![0.0; S::CODES * 4];
        let mut light = vec![0.0; S::CODES * 4];
        let mut curves: [Box<[f32]>; 3] = std::array::from_fn(|_| Box::default());
        for (channel, curve) in curves.iter_mut().enumerate() {
            for (code, pixel) in ramp.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                *pixel = [0.0, 0.0, 0.0, 1.0];
                pixel[channel] = S::from_code(code).unit();
            }
            convert(&ramp, &mut light)?;
            let light = light.as_chunks::<4>().0;
            // What the channel at its fullest adds to each output, and the output it adds
            // most to: the curve is read there, where it loses least.
            let full: [f32; 3] = std::array::from_fn(|output| {
                light.last().map_or(0.0, |pixel| pixel[output]) - offset[output]
            });
            let most = (0..3)
                .max_by(|&a, &b| full[a].abs().total_cmp(&full[b].abs()))
                .unwrap_or(0);
            let scale = if full[most] == 0.0 {
                0.0
            } else {
                full[most].recip()
            };
            *curve = light
                .iter()
                .map(|pixel| (pixel[most] - offset[most]) * scale)
                .collect();
            for (row, full) in matrix.iter_mut().zip(full) {
                row[channel] = full;
            }
        }
        Ok(Self {
            curves,
            matrix,
            offset,
        })
    }

    /// Whether `light`, the linear RGBA of `pixels`, is what these curves answer for
    /// them, within `tolerance` a channel.
    pub(super) fn agrees<S: Sample>(
        &self,
        pixels: &[[S; 4]],
        light: &[[f32; 4]],
        tolerance: f32,
    ) -> bool {
        let mut planes = [[0.0; BLOCK]; 3];
        pixels
            .chunks(BLOCK)
            .zip(light.chunks(BLOCK))
            .all(|(pixels, light)| {
                self.read(pixels, &mut planes);
                light.iter().enumerate().all(|(at, light)| {
                    (0..3).all(|channel| (planes[channel][at] - light[channel]).abs() <= tolerance)
                })
            })
    }

    /// The linear light of `pixels`, at most [`BLOCK`] of them, into `planes`.
    pub(super) fn read<S: Sample>(&self, pixels: &[[S; 4]], planes: &mut Planes) {
        for (channel, (plane, curve)) in planes.iter_mut().zip(&self.curves).enumerate() {
            // One comparison here in place of one a pixel.
            let curve = &curve[..S::CODES];
            for (light, pixel) in plane.iter_mut().zip(pixels) {
                *light = curve[pixel[channel].code()];
            }
        }
        mix(planes, self.matrix, self.offset);
    }
}

/// Mixes the three channels of each pixel by `matrix`, then adds `offset`.
pub(super) fn mix(planes: &mut Planes, matrix: [[f32; 3]; 3], offset: [f32; 3]) {
    let [red, green, blue] = planes;
    for ((red, green), blue) in red.iter_mut().zip(green).zip(blue) {
        let from = [*red, *green, *blue];
        let mixed = |row: usize| {
            let [a, b, c] = matrix[row];
            a * from[0] + b * from[1] + c * from[2] + offset[row]
        };
        (*red, *green, *blue) = (mixed(0), mixed(1), mixed(2));
    }
}

/// The light at half a code step past sRGB's `0.0..=1.0`, below and above.
fn srgb_bounds() -> (f32, f32) {
    (
        srgb_to_linear(-RGBA8_TOLERANCE),
        srgb_to_linear(1.0 + RGBA8_TOLERANCE),
    )
}

/// Whether a channel of the first `pixels` of `planes` lies outside `low..=high`; no NaN
/// does.
#[expect(
    clippy::needless_bitwise_bool,
    reason = "a branch a channel keeps the loop from taking a vector of them"
)]
fn any_outside(planes: &Planes, pixels: usize, (low, high): (f32, f32)) -> bool {
    planes.iter().any(|plane| {
        plane[..pixels]
            .iter()
            .fold(false, |any, &light| any | (light < low) | (light > high))
    })
}

/// `pixels` as RGBA8 in the working encoding, `linear` writing a block's linear light, or
/// `None` where a channel lands more than half a code step outside sRGB. The alpha is the
/// source's.
pub(super) fn to_rgba8<S: Sample, E>(
    pixels: &[[S; 4]],
    mut linear: impl FnMut(&[[S; 4]], &mut Planes) -> Result<(), E>,
) -> Result<Option<Vec<u8>>, E> {
    let bounds = srgb_bounds();
    let mut planes = [[0.0; BLOCK]; 3];
    // A look at some of the image finds most of the wide ones before a byte is written.
    for block in pixels.chunks(BLOCK).step_by(PROBED) {
        linear(block, &mut planes)?;
        if any_outside(&planes, block.len(), bounds) {
            return Ok(None);
        }
    }
    let codes = &*SRGB_CODES;
    let mut bytes = vec![0; pixels.len() * 4];
    for (block, bytes) in pixels
        .chunks(BLOCK)
        .zip(bytes.as_chunks_mut::<4>().0.chunks_mut(BLOCK))
    {
        linear(block, &mut planes)?;
        if any_outside(&planes, block.len(), bounds) {
            return Ok(None);
        }
        let [red, green, blue] = &planes;
        for ((((out, pixel), &red), &green), &blue) in
            bytes.iter_mut().zip(block).zip(red).zip(green).zip(blue)
        {
            *out = [
                codes.of(red),
                codes.of(green),
                codes.of(blue),
                pixel[3].byte(),
            ];
        }
    }
    Ok(Some(bytes))
}

/// `pixels` as `Rgba16Float` in the working encoding, `linear` writing a block's linear
/// light. The alpha is the source's; no channel is a NaN or an infinity.
pub(super) fn to_rgba16_float<S: Sample, E>(
    pixels: &[[S; 4]],
    mut linear: impl FnMut(&[[S; 4]], &mut Planes) -> Result<(), E>,
) -> Result<Vec<u8>, E> {
    let curve = &*SRGB_CURVE;
    let mut planes = [[0.0; BLOCK]; 3];
    let mut halves = [[0_u16; BLOCK]; 4];
    let mut bytes = vec![0; pixels.len() * 8];
    for (block, bytes) in pixels
        .chunks(BLOCK)
        .zip(bytes.as_chunks_mut::<8>().0.chunks_mut(BLOCK))
    {
        linear(block, &mut planes)?;
        let [red, green, blue, alpha] = &mut halves;
        for (halves, plane) in [red, green, blue].into_iter().zip(&mut planes) {
            for light in plane.iter_mut() {
                *light = curve.of(*light);
            }
            for (half, &channel) in halves.iter_mut().zip(&*plane) {
                *half = half_float::encode(channel);
            }
        }
        for (half, pixel) in alpha.iter_mut().zip(block) {
            *half = half_float::encode(pixel[3].unit());
        }
        for (at, out) in bytes.iter_mut().enumerate() {
            for (bytes, halves) in out.as_chunks_mut::<2>().0.iter_mut().zip(&halves) {
                *bytes = halves[at].to_le_bytes();
            }
        }
    }
    Ok(bytes)
}

/// The steps each octave of light is cut into, by the first bits of its mantissa.
const STEPS: u32 = 1 << STEP_BITS;
/// The bits [`STEPS`] takes.
const STEP_BITS: u32 = 7;
/// What of a float's bits falls inside one step.
const STEP_SHIFT: u32 = f32::MANTISSA_DIGITS - 1 - STEP_BITS;

/// The bits of `2^exponent`.
const fn power_bits(exponent: i32) -> u32 {
    ((exponent + 127) as u32) << (f32::MANTISSA_DIGITS - 1)
}

/// The byte sRGB encodes a linear channel as.
static SRGB_CODES: LazyLock<SrgbCodes> = LazyLock::new(SrgbCodes::new);

/// The nearest sRGB byte to a linear channel, clipped to `0.0..=1.0`: the same byte as
/// rounding [`linear_to_srgb`], since each step of light meets at most two bytes, and
/// the light where the second starts is kept.
struct SrgbCodes {
    /// The byte at the start of each step from [`LOW`](Self::LOW) to `1.0`.
    first: [u8; Self::LEN],
    /// The least light of the byte after each.
    next: [f32; 256],
}

impl SrgbCodes {
    /// `2^-13`: every light below it is byte `0`.
    const LOW: u32 = power_bits(-13);
    const LEN: usize = (13 * STEPS + 1) as usize;

    fn new() -> Self {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "light in 0..=1 encodes into 0..=1"
        )]
        let byte = |bits: u32| (linear_to_srgb(f32::from_bits(bits)) * 255.0).round() as u8;
        let mut next = [f32::INFINITY; 256];
        for (code, next) in (0..=254_u8).zip(&mut next) {
            // The bits of floats from zero to one stand in the floats' order.
            let (mut below, mut above) = (0, power_bits(0));
            while above - below > 1 {
                let middle = below.midpoint(above);
                if byte(middle) > code {
                    above = middle;
                } else {
                    below = middle;
                }
            }
            *next = f32::from_bits(above);
        }
        let mut first = [0; Self::LEN];
        for (step, first) in (0..).zip(&mut first) {
            *first = byte(Self::LOW + (step << STEP_SHIFT));
        }
        Self { first, next }
    }

    #[inline]
    fn of(&self, light: f32) -> u8 {
        let low = f32::from_bits(Self::LOW);
        // A NaN fails the first comparison and takes the low end.
        let light = if light > low { light } else { low };
        let light = if light < 1.0 { light } else { 1.0 };
        let first = self.first[((light.to_bits() - Self::LOW) >> STEP_SHIFT) as usize];
        first + u8::from(light >= self.next[usize::from(first)])
    }
}

/// The extended-range sRGB encoding of a linear channel.
static SRGB_CURVE: LazyLock<SrgbCurve> = LazyLock::new(SrgbCurve::new);

/// [`linear_to_srgb`] within one part in 100 000, a fortieth of a half float's step: a
/// line for each step of light.
struct SrgbCurve {
    /// Each step's line, as its value at zero and its slope.
    lines: [[f32; 2]; Self::LEN],
}

impl SrgbCurve {
    /// `2^-9`: every light below it is in the encoding's linear segment.
    const LOW: u32 = power_bits(-9);
    /// `2^7`, past PQ's 10 000 nits over 203 in any primaries a decode reads.
    const HIGH: u32 = power_bits(7);
    const LEN: usize = (16 * STEPS) as usize;

    fn new() -> Self {
        let encoded = |light: f64| {
            if light <= 0.003_130_8 {
                12.92 * light
            } else {
                1.055 * light.powf(1.0 / 2.4) - 0.055
            }
        };
        let mut lines = [[0.0; 2]; Self::LEN];
        for (step, line) in (0..).zip(&mut lines) {
            let edge = |step: u32| f64::from(f32::from_bits(Self::LOW + (step << STEP_SHIFT)));
            let (start, end) = (edge(step), edge(step + 1));
            let slope = (encoded(end) - encoded(start)) / (end - start);
            // The chord lies under the curve: raised by half of how far, it misses by as
            // much on either side.
            let under = encoded(start.midpoint(end)) - encoded(start).midpoint(encoded(end));
            #[expect(
                clippy::cast_possible_truncation,
                reason = "a line's two numbers narrowed to the channels' own type"
            )]
            {
                *line = [
                    (encoded(start) - slope * start + under / 2.0) as f32,
                    slope as f32,
                ];
            }
        }
        // Light below `LOW` takes the first line too.
        lines[0] = [0.0, 12.92];
        Self { lines }
    }

    /// The encoding of `light`; a NaN is zero, so that no conversion publishes one.
    #[inline]
    fn of(&self, light: f32) -> f32 {
        let bits = light.abs().to_bits();
        if bits >= Self::HIGH {
            return if light.is_nan() {
                0.0
            } else {
                linear_to_srgb(light)
            };
        }
        let [start, slope] = self.lines[(bits.saturating_sub(Self::LOW) >> STEP_SHIFT) as usize];
        (start + slope * f32::from_bits(bits)).copysign(light)
    }
}

#[cfg(test)]
mod tests {
    use super::{SRGB_CODES, SRGB_CURVE};
    use crate::styling::linear_to_srgb;

    /// The table answers the byte that rounding the encoding does, on both sides of every
    /// light where the byte changes, across the range and outside it.
    #[test]
    fn a_byte_is_the_encoding_rounded() {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "clamped to a byte"
        )]
        let rounded = |light: f32| (linear_to_srgb(light.clamp(0.0, 1.0)) * 255.0).round() as u8;
        let codes = &*SRGB_CODES;
        for next in &codes.next[..255] {
            for light in [next.next_down(), *next, next.next_up()] {
                assert_eq!(codes.of(light), rounded(light), "{light:e}");
            }
        }
        for bits in (0..=1.0_f32.to_bits()).step_by(9_973) {
            let light = f32::from_bits(bits);
            assert_eq!(codes.of(light), rounded(light), "{light:e}");
        }
        for (light, code) in [
            (-1.0, 0),
            (f32::NEG_INFINITY, 0),
            (f32::NAN, 0),
            (1.0_f32.next_up(), 255),
            (f32::INFINITY, 255),
        ] {
            assert_eq!(codes.of(light), code, "{light:e}");
        }
    }

    /// The curve stays within one part in 100 000 of the encoding, in either sign, and
    /// takes a NaN to zero.
    #[test]
    fn a_curve_follows_the_encoding() {
        let curve = &*SRGB_CURVE;
        for bits in (1..=300.0_f32.to_bits()).step_by(9_973) {
            for light in [f32::from_bits(bits), -f32::from_bits(bits)] {
                let (got, want) = (curve.of(light), linear_to_srgb(light));
                assert!(
                    (got - want).abs() <= 1.0e-5 * want.abs() + f32::MIN_POSITIVE,
                    "{light:e}: {got} against {want}"
                );
            }
        }
        assert_eq!(curve.of(0.0), 0.0);
        assert_eq!(curve.of(f32::NAN), 0.0);
    }
}
