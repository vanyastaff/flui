//! Color types and utilities for Flui.
//!
//! This module provides a comprehensive Color type with conversions between
//! different color spaces (RGB, HSL, HSV).

use std::hash::{Hash, Hasher};

/// Weights within this range keep the direct f32 Oklab mix and its cubes finite.
/// Larger weights use scaled arithmetic, rather than truncating extrapolation.
const MAX_DIRECT_LERP_WEIGHT: f64 = 1e6;

/// The largest magnitude a colour channel keeps: the largest finite value of the
/// `Rgba16Float` working target a wide window paints into (ADR-0256 §3). Bounded so the
/// product of two channels stays finite.
const MAX_EXTENDED_CHANNEL: f32 = 65_504.0;

/// A finite sRGB-encoded color with straight (unmultiplied) alpha (ADR-0470 §1).
///
/// Channels are in sRGB gamma space and hold extended range: a colour wider than sRGB,
/// such as [`Color::display_p3`] builds, keeps channels below `0.0` or above `1.0`
/// ([`Color::is_extended`]), each within `±65504`. The constructors from bytes, hex,
/// HSL, HSV and normalized `f32` arrays build colours in `0.0..=1.0`. Alpha is always in
/// `0.0..=1.0`. A narrow target clips each channel when the colour is written (ADR-0470
/// §2), and a reader defined only in range ([`Color::to_rgba8`], HSL, HSV, the contrast
/// queries) clips each channel first. The renderer premultiplies when it converts a
/// color for the GPU. Components retain floating-point precision through interpolation
/// and paint; explicit byte exports round to RGBA8. Private storage excludes NaN,
/// infinity and negative zero, making exact equality and hashing lawful. Transparent
/// colors retain authored hidden RGB.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Color {
    r: f32,
    g: f32,
    b: f32,
    a: f32,
}

impl Eq for Color {}

/// Explicit sRGB-encoded wire units, extended range included; deserialization cannot
/// bypass admission.
#[cfg(feature = "serde")]
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ColorWire {
    srgb: [f64; 3],
    alpha: f64,
}

#[cfg(feature = "serde")]
impl serde::Serialize for Color {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        ColorWire {
            srgb: [self.r, self.g, self.b].map(f64::from),
            alpha: f64::from(self.a),
        }
        .serialize(serializer)
    }
}

#[cfg(feature = "serde")]
impl<'de> serde::Deserialize<'de> for Color {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let wire = ColorWire::deserialize(deserializer)?;
        let bound = f64::from(MAX_EXTENDED_CHANNEL);
        if wire.srgb.iter().any(|v| !(-bound..=bound).contains(v))
            || !(0.0..=1.0).contains(&wire.alpha)
        {
            return Err(serde::de::Error::custom(
                "Color requires sRGB channels within ±65504 and alpha in 0..=1",
            ));
        }
        let [r, g, b] = wire.srgb;
        #[expect(
            clippy::cast_possible_truncation,
            reason = "wire range validated before narrowing to Color precision"
        )]
        let rgba = [r, g, b, wire.alpha].map(|v| v as f32);
        Ok(Self::from_extended_rgba(rgba))
    }
}

impl Hash for Color {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.to_rgba_f32_array().map(f32::to_bits).hash(state);
    }
}

/// Admit normalized channels, including saturating conversion results.
#[inline]
fn normalized(channel: f32) -> f32 {
    if channel.is_nan() || channel <= 0.0 {
        0.0
    } else {
        channel.min(1.0)
    }
}

/// Admit an extended-range colour channel: NaN becomes zero, negative zero positive
/// zero, and a magnitude past [`MAX_EXTENDED_CHANNEL`] (an infinity included) the bound
/// of its sign.
#[inline]
const fn extended(channel: f32) -> f32 {
    if channel.is_nan() {
        0.0
    } else {
        // Adding positive zero turns a negative zero positive and leaves every other
        // value as it is.
        channel.clamp(-MAX_EXTENDED_CHANNEL, MAX_EXTENDED_CHANNEL) + 0.0
    }
}

/// Clip a private finite extended channel to 0..=1 and round it at the explicit
/// byte boundary. Widening first preserves the side of each half-byte rounding
/// threshold.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "channels clipped to 0..=1 round into 0..=255"
)]
const fn byte_channel(channel: f32) -> u8 {
    (channel.clamp(0.0, 1.0) as f64 * 255.0 + 0.5) as u8
}

/// Linear Display P3 to linear sRGB, both D65, in `f64` so that each row sums to one
/// and white stays white once narrowed to `f32` (CSS Color 4, "Predefined color spaces").
const DISPLAY_P3_TO_SRGB: [[f64; 3]; 3] = [
    [1.224_940_176_280_559_8, -0.224_940_176_280_559_96, 0.0],
    [-0.042_056_954_709_688_16, 1.042_056_954_709_688, 0.0],
    [
        -0.019_637_554_590_334_432,
        -0.078_636_045_550_631_88,
        1.098_273_600_140_966_3,
    ],
];

/// Linear sRGB to linear Display P3, the inverse of [`DISPLAY_P3_TO_SRGB`].
const SRGB_TO_DISPLAY_P3: [[f64; 3]; 3] = [
    [0.822_461_968_714_362_3, 0.177_538_031_285_637_75, 0.0],
    [0.033_194_198_850_967, 0.966_805_801_149_033, 0.0],
    [
        0.017_082_630_303_135,
        0.072_397_440_599_544,
        0.910_519_929_097_321,
    ],
];

/// The sRGB transfer, extended to every real by mirroring it through zero (CSS Color 4):
/// an encoded channel to linear light.
fn decode_srgb_extended(encoded: f64) -> f64 {
    let magnitude = encoded.abs();
    let linear = if magnitude <= 0.040_45 {
        magnitude / 12.92
    } else {
        ((magnitude + 0.055) / 1.055).powf(2.4)
    };
    linear.copysign(encoded)
}

/// The inverse of [`decode_srgb_extended`]: linear light to an encoded channel.
fn encode_srgb_extended(linear: f64) -> f64 {
    let magnitude = linear.abs();
    let encoded = if magnitude <= 0.003_130_8 {
        magnitude * 12.92
    } else {
        1.055 * magnitude.powf(1.0 / 2.4) - 0.055
    };
    encoded.copysign(linear)
}

/// Convert sRGB-transfer channels from one set of D65 primaries to another through
/// `matrix`, sign kept through both transfers.
#[expect(
    clippy::cast_possible_truncation,
    reason = "the converted channels narrow to the f32 a Color stores"
)]
fn convert_primaries(rgb: [f32; 3], matrix: &[[f64; 3]; 3]) -> [f32; 3] {
    let linear = rgb.map(|channel| decode_srgb_extended(f64::from(channel)));
    matrix
        .map(|[r, g, b]| encode_srgb_extended(r * linear[0] + g * linear[1] + b * linear[2]) as f32)
}

/// A color in the Oklab perceptually uniform color space.
///
/// Produced by [`Color::to_oklab`]; consumed by [`Color::from_oklab`].
/// `L` is perceived lightness in roughly `[0, 1]`;
/// `a`/`b` are the green–red and blue–yellow opponent axes (small values,
/// typically within `[-0.4, 0.4]` for sRGB colors).
///
/// Reference: Björn Ottosson, "A perceptual color space for image
/// processing" (2020), <https://bottosson.github.io/posts/oklab/>.
#[derive(Copy, Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Oklab {
    /// Perceived lightness.
    pub l: f32,
    /// Green–red opponent axis.
    pub a: f32,
    /// Blue–yellow opponent axis.
    pub b: f32,
}

/// An Oklab colour with alpha, its `L`, `a`, `b` multiplied by `alpha`.
///
/// The space colours interpolate in ([`Color::lerp`], ADR-0149): a weighted sum of these
/// vectors is a premultiplied mix, so a component-wise animation of a colour (a spring,
/// say) runs on [`Color::to_premultiplied_oklab`] and converts back with
/// [`Color::from_premultiplied_oklab`]. `alpha` is in `[0, 1]` for a converted colour.
#[derive(Copy, Clone, Debug, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct PremultipliedOklab {
    /// Perceived lightness times alpha.
    pub l: f32,
    /// Green–red opponent axis times alpha.
    pub a: f32,
    /// Blue–yellow opponent axis times alpha.
    pub b: f32,
    /// Opacity in `[0, 1]`.
    pub alpha: f32,
}

impl Oklab {
    /// Multiply signed Oklab components by normalized alpha.
    fn premultiplied(self, alpha: f32) -> PremultipliedOklab {
        PremultipliedOklab {
            l: self.l * alpha,
            a: self.a * alpha,
            b: self.b * alpha,
            alpha,
        }
    }
}

impl Color {
    // ===== Constructors =====

    /// Creates a color from RGBA values (0-255).
    ///
    /// # Examples
    ///
    /// ```
    /// use flui_painting::styling::Color;
    ///
    /// let red = Color::rgba(255, 0, 0, 255);
    /// let semi_transparent = Color::rgba(100, 200, 150, 128);
    /// ```
    #[inline]
    #[must_use]
    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self {
            r: r as f32 / 255.0,
            g: g as f32 / 255.0,
            b: b as f32 / 255.0,
            a: a as f32 / 255.0,
        }
    }

    /// Creates a fully opaque color from RGB values (0-255).
    ///
    /// Equivalent to `Color::rgba(r, g, b, 255)`.
    ///
    /// # Examples
    ///
    /// ```
    /// use flui_painting::styling::Color;
    ///
    /// let blue = Color::rgb(0, 0, 255);
    /// assert!(blue.is_opaque());
    /// ```
    #[inline]
    #[must_use]
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self::rgba(r, g, b, 255)
    }

    /// Creates a color from a 32-bit ARGB value.
    ///
    /// Format: 0xAARRGGBB (alpha, red, green, blue)
    ///
    /// # Examples
    ///
    /// ```
    /// use flui_painting::styling::Color;
    ///
    /// let red = Color::from_argb(0xFFFF0000);
    /// assert_eq!(red, Color::rgb(255, 0, 0));
    /// ```
    #[inline]
    #[must_use]
    pub const fn from_argb(argb: u32) -> Self {
        let a = ((argb >> 24) & 0xFF) as u8;
        let r = ((argb >> 16) & 0xFF) as u8;
        let g = ((argb >> 8) & 0xFF) as u8;
        let b = (argb & 0xFF) as u8;
        Self::rgba(r, g, b, a)
    }

    /// Creates a color from a hex string.
    ///
    /// Supports formats: "#RRGGBB", "RRGGBB", "#AARRGGBB", "AARRGGBB"
    ///
    /// # Errors
    ///
    /// Returns [`ParseColorError::InvalidLength`] if the string is not 6 or 8
    /// characters (excluding the optional `#` prefix).
    ///
    /// Returns [`ParseColorError::InvalidHex`] if the string contains
    /// non-hexadecimal characters.
    ///
    /// # Examples
    ///
    /// ```
    /// use flui_painting::styling::Color;
    ///
    /// let red = Color::from_hex("#FF0000").unwrap();
    /// let blue = Color::from_hex("0000FF").unwrap();
    /// let semi_transparent = Color::from_hex("#80FF0000").unwrap();
    ///
    /// assert!(Color::from_hex("invalid").is_err());
    /// ```
    #[inline]
    pub fn from_hex(hex: &str) -> Result<Self, ParseColorError> {
        let hex = hex.trim_start_matches('#');

        match hex.len() {
            6 => {
                let rgb = u32::from_str_radix(hex, 16).map_err(|_| ParseColorError::InvalidHex)?;
                Ok(Self::from_argb((0xFF << 24) | rgb))
            }
            8 => {
                let argb = u32::from_str_radix(hex, 16).map_err(|_| ParseColorError::InvalidHex)?;
                Ok(Self::from_argb(argb))
            }
            _ => Err(ParseColorError::InvalidLength),
        }
    }

    /// A Display P3 colour (sRGB transfer, D65 white), kept outside sRGB as extended-range
    /// channels (ADR-0470 §1).
    ///
    /// A colour inside sRGB converts to channels in `0.0..=1.0`; one outside it keeps a
    /// channel below `0.0` or above `1.0`, which a wide target shows and a narrow target
    /// clips. A channel outside `0.0..=1.0` is taken as extended P3 the same way; NaN reads
    /// as zero. Alpha saturates to `0.0..=1.0`.
    ///
    /// # Examples
    ///
    /// ```
    /// use flui_painting::styling::Color;
    ///
    /// assert_eq!(Color::display_p3(1.0, 1.0, 1.0, 1.0), Color::WHITE);
    /// let red = Color::display_p3(1.0, 0.0, 0.0, 1.0);
    /// assert!(red.is_extended());
    /// assert!(red.red_f32() > 1.0 && red.green_f32() < 0.0);
    /// assert_eq!(red.to_rgba8(), [255, 0, 0, 255]);
    /// ```
    #[must_use]
    pub fn display_p3(r: f32, g: f32, b: f32, a: f32) -> Self {
        let [r, g, b] = convert_primaries([r, g, b].map(extended), &DISPLAY_P3_TO_SRGB);
        Self::from_extended_rgba([r, g, b, a])
    }

    /// Whether any colour channel lies outside `0.0..=1.0`: a colour wider than sRGB.
    #[inline]
    #[must_use]
    pub fn is_extended(&self) -> bool {
        [self.r, self.g, self.b]
            .iter()
            .any(|channel| !(0.0..=1.0).contains(channel))
    }

    /// Admit extended-range colour channels and a normalized alpha.
    fn from_extended_rgba(rgba: [f32; 4]) -> Self {
        let [r, g, b, a] = rgba;
        Self {
            r: extended(r),
            g: extended(g),
            b: extended(b),
            a: normalized(a),
        }
    }

    /// The colour channels clipped to `0.0..=1.0`, alpha as it is: what a reader defined
    /// only in range reads.
    pub(crate) fn clipped_rgba(&self) -> [f32; 4] {
        [
            self.r.clamp(0.0, 1.0),
            self.g.clamp(0.0, 1.0),
            self.b.clamp(0.0, 1.0),
            self.a,
        ]
    }

    // ===== Component accessors =====

    /// Returns the alpha channel as an opacity value in `0.0..=1.0`.
    #[inline]
    #[must_use]
    pub const fn opacity(&self) -> f32 {
        self.a
    }

    // ===== Modifiers =====

    /// Returns a new color with the specified alpha value (0-255).
    ///
    /// # Examples
    ///
    /// ```
    /// use flui_painting::styling::Color;
    ///
    /// let opaque_red = Color::rgb(255, 0, 0);
    /// let transparent_red = opaque_red.with_alpha(128);
    ///
    /// assert_eq!(transparent_red.to_rgba8()[3], 128);
    /// ```
    #[inline]
    #[must_use]
    pub const fn with_alpha(&self, alpha: u8) -> Self {
        Self {
            a: alpha as f32 / 255.0,
            ..*self
        }
    }

    /// Returns a new color with the specified opacity (0.0-1.0).
    ///
    /// Values saturate to the valid range; NaN becomes zero. No byte quantization
    /// occurs until an explicit export such as [`Self::to_rgba8`].
    ///
    /// # Examples
    ///
    /// ```
    /// use flui_painting::styling::Color;
    ///
    /// let opaque = Color::rgb(255, 0, 0);
    /// let half = opaque.with_opacity(0.5);
    ///
    /// assert_eq!(half.opacity(), 0.5);
    /// ```
    #[inline]
    #[must_use]
    pub fn with_opacity(&self, opacity: f64) -> Self {
        #[expect(clippy::cast_possible_truncation, reason = "normalized alpha uses f32")]
        let alpha = normalized(opacity.clamp(0.0, 1.0) as f32);
        Self { a: alpha, ..*self }
    }

    /// Returns a new color with the specified red component.
    #[inline]
    #[must_use]
    pub const fn with_red(&self, red: u8) -> Self {
        Self {
            r: red as f32 / 255.0,
            ..*self
        }
    }

    /// Returns a new color with the specified green component.
    #[inline]
    #[must_use]
    pub const fn with_green(&self, green: u8) -> Self {
        Self {
            g: green as f32 / 255.0,
            ..*self
        }
    }

    /// Returns a new color with the specified blue component.
    #[inline]
    #[must_use]
    pub const fn with_blue(&self, blue: u8) -> Self {
        Self {
            b: blue as f32 / 255.0,
            ..*self
        }
    }

    // ===== Checks =====

    /// Returns true if this color is fully transparent (alpha = 0).
    #[inline]
    #[must_use]
    pub const fn is_transparent(&self) -> bool {
        self.a == 0.0
    }

    /// Returns true if this color is fully opaque (normalized alpha = 1).
    #[inline]
    #[must_use]
    pub const fn is_opaque(&self) -> bool {
        self.a == 1.0
    }

    // ===== Operations =====

    /// Interpolates from `a` to `b` in Oklab with premultiplied alpha, `t` clamped to
    /// `[0, 1]` (ADR-0149).
    ///
    /// Both colours are converted to Oklab, their `L`, `a`, `b` weighted by alpha
    /// ([`Color::to_premultiplied_oklab`]), mixed, and divided by the mixed alpha
    /// ([`Color::from_premultiplied_oklab`]). Oklab keeps perceived lightness even (black
    /// to white is `rgb(99, 99, 99)` half way, where a gamma-sRGB mix gives 128), and
    /// premultiplying keeps a fade to transparent on the opaque end's hue instead of
    /// darkening toward the transparent end's black. Where the mixed alpha is zero the
    /// colour components mix straight. Each channel clips to the range `0.0..=1.0` and
    /// the two endpoints span together: a mix of colours inside sRGB stays inside it, and
    /// a mix of extended colours keeps their range.
    ///
    /// `t <= 0` returns `a` and `t >= 1` returns `b` exactly; a NaN `t` returns `a`. The
    /// [`Lerp`](flui_foundation::geometry::Lerp) impl is the same interpolation without the
    /// clamp, for overshooting curves.
    ///
    /// # Examples
    ///
    /// ```
    /// use flui_painting::styling::Color;
    ///
    /// assert_eq!(Color::lerp(Color::BLACK, Color::WHITE, 0.5).to_rgba8(), [99, 99, 99, 255]);
    /// // A fade to transparent keeps the red.
    /// let half = Color::lerp(Color::rgb(255, 0, 0), Color::TRANSPARENT, 0.5);
    /// assert_eq!(half.opacity(), 0.5);
    /// assert_eq!(half.to_rgba8(), [255, 0, 0, 128]);
    /// ```
    #[must_use]
    pub fn lerp(a: Color, b: Color, t: f64) -> Color {
        if t.is_nan() {
            return a;
        }
        Self::lerp_unclamped(a, b, t.clamp(0.0, 1.0))
    }

    /// [`Self::lerp`] without the clamp: `t` outside `[0, 1]` extrapolates and the result
    /// saturates to the range [`Self::lerp`] clips to, and past a weight of `1e6` to
    /// `0.0..=1.0`. `t == 0` and `t == 1` return the endpoints exactly; a NaN `t` returns
    /// `a`.
    pub(crate) fn lerp_unclamped(a: Color, b: Color, t: f64) -> Color {
        if t == 0.0 || t.is_nan() || a == b {
            return a;
        }
        if t == 1.0 {
            return b;
        }
        let (la, lb) = (a.to_oklab(), b.to_oklab());
        if t.abs() > MAX_DIRECT_LERP_WEIGHT {
            return Self::lerp_scaled(a, b, la, lb, t);
        }
        #[expect(
            clippy::cast_possible_truncation,
            reason = "direct mix weight is finite and bounded; f32 is color math precision"
        )]
        let (wide_t, t) = (t, t as f32);
        let mix = |from: f32, to: f32| from + (to - from) * t;
        if a.a == b.a {
            // Equal alphas cancel out of the premultiplied mix exactly: mix straight
            // and keep the alpha (the common opaque-to-opaque case, no divisions).
            let straight = Oklab {
                l: mix(la.l, lb.l),
                a: mix(la.a, lb.a),
                b: mix(la.b, lb.b),
            };
            return Color::from_oklab_between(straight, a.a, a, b);
        }
        // Mixed in `f64`: toward a transparent end the weights cancel (`a * (1 - t)` with
        // `1 - t` near the `f32` epsilon), and the numerator and the alpha it is divided
        // by would each round differently, shifting the colour at vanishing alpha.
        let (alpha_a, alpha_b) = (f64::from(a.a), f64::from(b.a));
        let wide_mix = |from: f64, to: f64| from + (to - from) * wide_t;
        let alpha = wide_mix(alpha_a, alpha_b);
        #[expect(
            clippy::cast_possible_truncation,
            reason = "mixed alpha is in [0, 1]; narrowing is the output's f32 precision"
        )]
        let alpha32 = alpha as f32;
        if alpha32 > 0.0 {
            #[expect(
                clippy::cast_possible_truncation,
                reason = "the divided components are Oklab values; f32 is color math precision"
            )]
            let component = |from: f32, to: f32| {
                (wide_mix(f64::from(from) * alpha_a, f64::from(to) * alpha_b) / alpha) as f32
            };
            let lab = Oklab {
                l: component(la.l, lb.l),
                a: component(la.a, lb.a),
                b: component(la.b, lb.b),
            };
            return Color::from_oklab_between(lab, alpha32, a, b);
        }
        // No alpha to weight by at this `t`: mix the colour straight, fully transparent.
        let straight = Oklab {
            l: mix(la.l, lb.l),
            a: mix(la.a, lb.a),
            b: mix(la.b, lb.b),
        };
        Color::from_oklab_between(straight, 0.0, a, b)
    }

    /// Evaluate an affine mix divided by |t|, so even infinite directional
    /// limits retain endpoint differences without overflowing intermediate sums.
    fn lerp_scaled(a: Color, b: Color, la: Oklab, lb: Oklab, t: f64) -> Self {
        let inverse_scale = t.abs().recip();
        let weight = t.signum();
        let from = [la.l, la.a, la.b].map(f64::from);
        let to = [lb.l, lb.a, lb.b].map(f64::from);
        let mix = |from: f64, to: f64| from * inverse_scale + (to - from) * weight;
        let straight = std::array::from_fn(|i| mix(from[i], to[i]));
        if a.a == b.a {
            return Self::from_scaled_oklab(straight, inverse_scale, a.a);
        }
        let (from_alpha, to_alpha) = (f64::from(a.a), f64::from(b.a));
        let alpha_scaled = mix(from_alpha, to_alpha);
        if alpha_scaled <= 0.0 {
            return Self::from_scaled_oklab(straight, inverse_scale, 0.0);
        }
        let premultiplied = std::array::from_fn(|i| mix(from[i] * from_alpha, to[i] * to_alpha));
        #[expect(
            clippy::cast_possible_truncation,
            reason = "positive extrapolated alpha saturates before narrowing"
        )]
        let alpha = (alpha_scaled / inverse_scale).min(1.0) as f32;
        Self::from_scaled_oklab(premultiplied, alpha_scaled, alpha)
    }

    /// Oklab to linear sRGB is homogeneous of degree three. Convert a bounded
    /// direction through the color crate, then restore magnitude with saturated
    /// division. This keeps the output clamp without overflowing Oklab cubes.
    fn from_scaled_oklab(components: [f64; 3], divisor: f64, alpha: f32) -> Self {
        let magnitude = components.into_iter().map(f64::abs).fold(0.0, f64::max);
        if magnitude == 0.0 {
            return Self::from_rgba_f32_array([0.0, 0.0, 0.0, alpha]);
        }
        #[expect(
            clippy::cast_possible_truncation,
            reason = "normalized Oklab direction components are within [-1, 1]"
        )]
        let [l, a, b] = components.map(|component| (component / magnitude) as f32);
        let linear =
            color::AlphaColor::<color::Oklab>::new([l, a, b, alpha]).convert::<color::LinearSrgb>();
        let inverse_magnitude = divisor / magnitude;
        let threshold = inverse_magnitude * inverse_magnitude * inverse_magnitude;
        let restore = |channel: f32| {
            let channel = f64::from(channel);
            if channel <= 0.0 {
                0.0
            } else if channel >= threshold {
                1.0
            } else {
                #[expect(
                    clippy::cast_possible_truncation,
                    reason = "channel below positive threshold restores within [0, 1]"
                )]
                {
                    (channel / threshold) as f32
                }
            }
        };
        let [r, g, b, _] = linear.components;
        let restored = [restore(r), restore(g), restore(b), alpha];
        let mut converted =
            color::AlphaColor::<color::LinearSrgb>::new(restored).convert::<color::Srgb>();
        // The transfer function fixes zero and one exactly. Preserve output
        // saturation even if the upstream floating evaluation rounds inward.
        for (channel, linear) in converted.components[..3].iter_mut().zip(restored) {
            if linear == 0.0 || linear == 1.0 {
                *channel = linear;
            }
        }
        Self::from_rgba_f32_array(converted.components)
    }

    /// Converts to a 32-bit ARGB value in `0xAARRGGBB` format.
    ///
    /// Clips each channel to `0.0..=1.0` and rounds it to a byte. Byte-authored colors round-trip
    /// through [`Color::from_argb`]; fractional channels lose precision here.
    #[inline]
    #[must_use]
    pub const fn to_argb(&self) -> u32 {
        let [r, g, b, a] = self.to_rgba8();
        u32::from_be_bytes([a, r, g, b])
    }

    /// Exports gamma-encoded RGBA8, clipping each channel to `0.0..=1.0` and rounding it to nearest.
    /// Fractional colors deliberately lose precision, and extended ones their range, at this byte boundary.
    #[must_use]
    pub const fn to_rgba8(&self) -> [u8; 4] {
        [
            byte_channel(self.r),
            byte_channel(self.g),
            byte_channel(self.b),
            byte_channel(self.a),
        ]
    }

    /// Formats as an uppercase hex string: `#RRGGBB` when fully opaque,
    /// `#AARRGGBB` otherwise.
    ///
    /// Byte-authored colors round-trip through [`Color::from_hex`]. Fractional
    /// colors quantize at this export; use normalized components or serde to retain them.
    #[must_use]
    #[inline]
    pub fn to_hex(&self) -> String {
        let [r, g, b, a] = self.to_rgba8();
        // Lookup table avoids format! machinery (no padding, no Display trait
        // dispatch).
        const HEX: &[u8; 16] = b"0123456789ABCDEF";

        if self.is_opaque() {
            let mut s = String::with_capacity(7);
            s.push('#');
            for &b in &[r, g, b] {
                s.push(HEX[(b >> 4) as usize] as char);
                s.push(HEX[(b & 0x0F) as usize] as char);
            }
            s
        } else {
            let mut s = String::with_capacity(9);
            s.push('#');
            for &b in &[a, r, g, b] {
                s.push(HEX[(b >> 4) as usize] as char);
                s.push(HEX[(b & 0x0F) as usize] as char);
            }
            s
        }
    }

    /// Returns the RGBA channels as an `[r, g, b, a]` array of `f32` values: the colour
    /// channels sRGB-encoded, outside `0.0..=1.0` for an extended colour, and alpha in
    /// `0.0..=1.0`.
    #[inline]
    #[must_use]
    pub const fn to_rgba_f32_array(&self) -> [f32; 4] {
        [self.r, self.g, self.b, self.a]
    }

    /// Creates a color from an `[r, g, b, a]` array of `f32` values in
    /// `0.0..=1.0`.
    ///
    /// Values saturate to `0.0..=1.0`; NaN and negative infinity become zero,
    /// positive infinity becomes one, and negative zero becomes positive zero.
    /// Authored hidden RGB is retained when alpha is zero.
    #[inline]
    #[must_use]
    pub fn from_rgba_f32_array(rgba: [f32; 4]) -> Self {
        let [r, g, b, a] = rgba.map(normalized);
        Self { r, g, b, a }
    }

    /// Returns the red channel as an sRGB-encoded `f32`, outside `0.0..=1.0` for an extended colour.
    #[inline]
    #[must_use]
    pub const fn red_f32(&self) -> f32 {
        self.r
    }

    /// Returns the green channel as an sRGB-encoded `f32`, outside `0.0..=1.0` for an extended colour.
    #[inline]
    #[must_use]
    pub const fn green_f32(&self) -> f32 {
        self.g
    }

    /// Returns the blue channel as an sRGB-encoded `f32`, outside `0.0..=1.0` for an extended colour.
    #[inline]
    #[must_use]
    pub const fn blue_f32(&self) -> f32 {
        self.b
    }

    /// Returns the alpha channel as an `f32` in `0.0..=1.0`.
    #[inline]
    #[must_use]
    pub const fn alpha_f32(&self) -> f32 {
        self.a
    }

    // ===== Helper methods for rendering =====

    /// Alpha-blends this color over `background` (Porter-Duff "source over",
    /// straight alpha, gamma space).
    ///
    /// Uses a float formulation: the background keeps
    /// `back = a_bg · (1 − a_fg)` of its alpha, the result's alpha is
    /// `a_fg + back` (exactly 1 over an opaque background), each channel is
    /// `(fg · a_fg + bg · back) / alpha`. Channels retain float precision, extended
    /// range included. An opaque source or transparent backdrop returns `self`;
    /// a transparent source returns `background`.
    #[must_use]
    #[inline]
    pub fn blend_over(&self, background: Color) -> Color {
        // Fast paths
        if self.a == 1.0 {
            return *self;
        }
        if self.a == 0.0 {
            return background;
        }
        if background.a == 0.0 {
            return *self;
        }

        self.blend_over_scalar(background)
    }

    /// `(a_fg, back, alpha)` for [`Color::blend_over`], or `None` when the
    /// result is fully transparent.
    #[inline]
    fn blend_over_factors(&self, background: Color) -> Option<(f32, f32, f32)> {
        let alpha = self.a;
        let inv_alpha = 1.0 - alpha;
        if background.a == 1.0 {
            return Some((alpha, inv_alpha, 1.0));
        }
        let back = background.a * inv_alpha;
        let out = alpha + back;
        (out > 0.0).then_some((alpha, back, out))
    }

    #[inline]
    fn blend_over_scalar(&self, background: Color) -> Color {
        let Some((alpha, back, out)) = self.blend_over_factors(background) else {
            return Color::TRANSPARENT;
        };
        let channel = |fg: f32, bg: f32| (fg * alpha + bg * back) / out;
        Color::from_extended_rgba([
            channel(self.r, background.r),
            channel(self.g, background.g),
            channel(self.b, background.b),
            out,
        ])
    }

    /// Multiplies each channel (including alpha) componentwise with `other`.
    #[inline]
    #[must_use]
    pub const fn multiply(&self, other: Color) -> Color {
        // Products of channels within ±65504 stay finite; `extended` bounds them again
        // and turns a negative zero positive.
        Color {
            r: extended(self.r * other.r),
            g: extended(self.g * other.g),
            b: extended(self.b * other.b),
            a: self.a * other.a,
        }
    }

    /// Darkens the color by scaling the RGB channels by `factor` (clamped to
    /// `0.0..=1.0`).
    ///
    /// `0.0` yields black; `1.0` leaves the color unchanged. Alpha is
    /// preserved.
    #[inline]
    #[must_use]
    pub fn darken(&self, factor: f32) -> Color {
        let factor = factor.clamp(0.0, 1.0);
        Color::from_extended_rgba([self.r * factor, self.g * factor, self.b * factor, self.a])
    }

    /// Lightens the color by moving the RGB channels toward white by
    /// `factor` (clamped to `0.0..=1.0`).
    ///
    /// `0.0` leaves the color unchanged; `1.0` yields white. Alpha is
    /// preserved.
    #[inline]
    #[must_use]
    pub fn lighten(&self, factor: f32) -> Color {
        let factor = factor.clamp(0.0, 1.0);
        Color::from_extended_rgba([
            self.r + (1.0 - self.r) * factor,
            self.g + (1.0 - self.g) * factor,
            self.b + (1.0 - self.b) * factor,
            self.a,
        ])
    }

    /// Returns relative luminance in `0.0..=1.0`, using linear sRGB channels, each
    /// clipped to `0.0..=1.0` first.
    ///
    /// Alpha is excluded. For a translucent painted surface, first composite
    /// over its actual opaque backdrop with [`Self::blend_over`].
    #[inline]
    #[must_use]
    pub fn luminance(&self) -> f32 {
        let [r, g, b, _] = self.clipped_rgba();
        0.2126 * srgb_to_linear(r) + 0.7152 * srgb_to_linear(g) + 0.0722 * srgb_to_linear(b)
    }

    /// Returns `true` when white contrasts more strongly with this RGB than black.
    /// Uses [`Self::luminance`]; an exact contrast tie is classified as light.
    #[inline]
    #[must_use]
    pub fn is_dark(&self) -> bool {
        let luminance = f64::from(self.luminance()) + 0.05;
        1.05 / luminance > luminance / 0.05
    }

    /// Returns `true` when black contrasts at least as strongly as white.
    /// Uses the same RGB and alpha policy as [`Self::is_dark`].
    #[inline]
    #[must_use]
    pub fn is_light(&self) -> bool {
        !self.is_dark()
    }

    /// Chooses black or white with the greatest contrast over an opaque background.
    ///
    /// Uses the [WCAG relative-luminance contrast ratio](https://www.w3.org/WAI/WCAG22/Understanding/contrast-minimum.html).
    /// Alpha is excluded: composite a translucent surface over its actual opaque
    /// backdrop first. This color choice alone does not establish application accessibility.
    #[inline]
    #[must_use]
    pub fn contrasting_text_color(&self) -> Color {
        if self.is_dark() {
            Color::WHITE
        } else {
            Color::BLACK
        }
    }

    // ===== Perceptual (Oklab) interpolation =====

    /// Convert to Oklab (perceptually uniform, Björn Ottosson 2020).
    ///
    /// Uses the `color` crate's sRGB-to-Oklab conversion, which takes an extended colour
    /// as it is. See the [Oklab definition](https://bottosson.github.io/posts/oklab/).
    /// Alpha is not part of Oklab and is carried separately by the caller.
    #[must_use]
    pub fn to_oklab(self) -> Oklab {
        let converted = color::AlphaColor::<color::Srgb>::new(self.to_rgba_f32_array())
            .convert::<color::Oklab>();
        let [l, a, b, _] = converted.components;
        Oklab { l, a, b }
    }

    /// Convert from Oklab back to sRGB, with byte alpha in `0..=255`.
    ///
    /// Uses the `color` crate's Oklab-to-sRGB conversion. Out-of-gamut results
    /// are clamped per channel.
    #[must_use]
    pub fn from_oklab(lab: Oklab, alpha: u8) -> Color {
        Self::from_oklab_normalized(lab, f32::from(alpha) / 255.0)
    }

    /// Convert before clamping: signed Oklab axes are not normalized channels.
    fn from_oklab_normalized(lab: Oklab, alpha: f32) -> Self {
        let converted = color::AlphaColor::<color::Oklab>::new([lab.l, lab.a, lab.b, alpha])
            .convert::<color::Srgb>();
        Self::from_rgba_f32_array(converted.components)
    }

    /// Converted from Oklab with the extended range kept: a channel within half a code
    /// step (`1/510`) of `0.0..=1.0` is conversion round-off and lands in the range, as a
    /// converted image's does (ADR-0470 §3); one further out is a wide colour.
    fn from_oklab_extended(lab: Oklab, alpha: f32) -> Self {
        const ROUND_OFF: f32 = 1.0 / 510.0;
        let converted = color::AlphaColor::<color::Oklab>::new([lab.l, lab.a, lab.b, alpha])
            .convert::<color::Srgb>();
        let [r, g, b, alpha] = converted.components;
        let snapped = |channel: f32| {
            if (-ROUND_OFF..=1.0 + ROUND_OFF).contains(&channel) {
                channel.clamp(0.0, 1.0)
            } else {
                channel
            }
        };
        Self::from_extended_rgba([snapped(r), snapped(g), snapped(b), alpha])
    }

    /// A mix of `from` and `to` converted from Oklab, each channel clipped to the range
    /// `0.0..=1.0` and the two endpoints span together.
    fn from_oklab_between(lab: Oklab, alpha: f32, from: Color, to: Color) -> Self {
        let converted = color::AlphaColor::<color::Oklab>::new([lab.l, lab.a, lab.b, alpha])
            .convert::<color::Srgb>();
        let [r, g, b, alpha] = converted.components;
        let between = |channel: f32, low: f32, high: f32| {
            // NaN reads as zero, as everywhere a colour is admitted.
            let channel = if channel.is_nan() { 0.0 } else { channel };
            channel.clamp(low.min(high).min(0.0), low.max(high).max(1.0))
        };
        Self::from_extended_rgba([
            between(r, from.r, to.r),
            between(g, from.g, to.g),
            between(b, from.b, to.b),
            alpha,
        ])
    }

    /// Converts to Oklab with alpha in `[0, 1]`, the colour components multiplied by it —
    /// the space [`Color::lerp`] mixes in. Any linear combination of these vectors is a
    /// premultiplied mix; [`Color::from_premultiplied_oklab`] converts back.
    ///
    /// # Examples
    ///
    /// ```
    /// use flui_painting::styling::Color;
    ///
    /// let clear = Color::rgba(255, 0, 0, 0).to_premultiplied_oklab();
    /// assert_eq!((clear.l, clear.a, clear.b, clear.alpha), (0.0, 0.0, 0.0, 0.0));
    /// ```
    #[must_use]
    pub fn to_premultiplied_oklab(self) -> PremultipliedOklab {
        self.to_oklab().premultiplied(self.a)
    }

    /// Converts a premultiplied Oklab vector back to a colour: the components are divided
    /// by `alpha`, which saturates into `[0, 1]`. A channel outside `0.0..=1.0` keeps its
    /// extended value (ADR-0470 §1), so a spring over a wide colour stays wide; one within
    /// half a code step (`1/510`) of the range is round-off and lands in it.
    ///
    /// A vector with no positive alpha (zero, negative or NaN) carries no colour and
    /// returns [`Color::TRANSPARENT`]. Inverts [`Color::to_premultiplied_oklab`] up to
    /// floating-point conversion error; subnormal alpha reduces RGB precision.
    ///
    /// # Examples
    ///
    /// ```
    /// use flui_painting::styling::Color;
    /// use flui_foundation::geometry::ApproxEq;
    ///
    /// let red = Color::rgb(255, 0, 0);
    /// assert!(Color::from_premultiplied_oklab(red.to_premultiplied_oklab()).approx_eq(&red));
    /// ```
    #[must_use]
    pub fn from_premultiplied_oklab(premultiplied: PremultipliedOklab) -> Color {
        let alpha = premultiplied.alpha;
        if alpha.is_nan() || alpha <= 0.0 {
            return Color::TRANSPARENT;
        }
        let lab = Oklab {
            l: premultiplied.l / alpha,
            a: premultiplied.a / alpha,
            b: premultiplied.b / alpha,
        };
        // Direct division above avoids overflowing 1/alpha for subnormal alpha.
        Color::from_oklab_extended(lab, alpha)
    }

    /// Samples a multi-stop color ramp at position `t` (clamped to
    /// `0.0..=1.0`), like evaluating a gradient.
    ///
    /// `stops` are `(color, position)` pairs sorted by ascending position.
    /// Returns `Color::TRANSPARENT` for an empty slice, and the nearest
    /// endpoint color when `t` falls outside the stop range.
    #[must_use]
    #[inline]
    pub fn lerp_multi_stop(stops: &[(Color, f32)], t: f32) -> Color {
        if stops.is_empty() {
            return Color::TRANSPARENT;
        }

        if stops.len() == 1 {
            return stops[0].0;
        }

        let t = t.clamp(0.0, 1.0);

        // Binary search for the interval containing t — O(log n) vs O(n) linear scan.
        // partition_point returns the first index where stop > t,
        // so the bracket is [idx-1, idx].
        let idx = stops.partition_point(|&(_, stop)| stop <= t);

        if idx == 0 {
            return stops[0].0;
        }
        if idx >= stops.len() {
            return stops[stops.len() - 1].0;
        }

        let (color1, stop1) = stops[idx - 1];
        let (color2, stop2) = stops[idx];

        let range = stop2 - stop1;
        if range.abs() < f32::EPSILON {
            return color1;
        }

        let local_t = (t - stop1) / range;
        Color::lerp(color1, color2, f64::from(local_t))
    }

    /// Composites `self` (the **source**) over `dst` (the **destination**)
    /// using `mode`, returning the straight-alpha result.
    ///
    /// This generalizes [`Color::blend_over`] (the [`SrcOver`] case) to the full
    /// Porter-Duff operator set plus the W3C separable and non-separable blend
    /// modes. It is the per-pixel function behind `ui.ColorFilter.mode(color,
    /// mode)`, where the filter computes `mode(src = color, dst = each layer
    /// pixel)` before the layer is merged with its background.
    ///
    /// Channels are treated as straight (un-premultiplied), sRGB-*encoded*
    /// values normalized to `[0, 1]` — the same non-color-managed space
    /// [`Color::blend_over`] and the GPU blend pipeline use, so the Porter-Duff
    /// results agree with hardware blending on an 8-bit target. `Src`, `Dst`,
    /// `SrcOver` and `DstOver` keep an extended colour's range; every other mode,
    /// whose formula is defined in `[0, 1]`, clips both colours' channels first.
    ///
    /// [`SrcOver`]: crate::paint::BlendMode::SrcOver
    #[must_use]
    pub fn blend(&self, dst: Color, mode: crate::paint::BlendMode) -> Color {
        use crate::paint::BlendMode;

        let [src_r, src_g, src_b, src_a] = self.clipped_rgba();
        let [dst_r, dst_g, dst_b, dst_a] = dst.clipped_rgba();
        let source = [src_r, src_g, src_b];
        let backdrop = [dst_r, dst_g, dst_b];

        // The output color is accumulated premultiplied, then un-premultiplied
        // once at the end. The Modulate and Porter-Duff formulas read the
        // premultiplied channels; the advanced ones read straight channels.
        let src_pm = [src_r * src_a, src_g * src_a, src_b * src_a];
        let dst_pm = [dst_r * dst_a, dst_g * dst_a, dst_b * dst_a];

        // Porter-Duff coverage blend: r = Fa * src_premul + Fb * dst_premul
        // (and the same for alpha).
        let coverage = |fa: f32, fb: f32| {
            [
                (src_pm[0] * fa + dst_pm[0] * fb).clamp(0.0, 1.0),
                (src_pm[1] * fa + dst_pm[1] * fb).clamp(0.0, 1.0),
                (src_pm[2] * fa + dst_pm[2] * fb).clamp(0.0, 1.0),
                (src_a * fa + dst_a * fb).clamp(0.0, 1.0),
            ]
        };
        // Separable and non-separable modes composite source-over with a
        // per-mode blend function B(Cb, Cs) (W3C Compositing and Blending
        // Level 1, §10–11):
        //   co = αs·(1-αb)·Cs + αs·αb·B(Cb,Cs) + (1-αs)·αb·Cb   (premultiplied)
        //   αo = αs + αb·(1-αs)
        let advanced = |blended: [f32; 3]| {
            let composite = |cs: f32, cb: f32, b: f32| {
                src_a * (1.0 - dst_a) * cs + src_a * dst_a * b + (1.0 - src_a) * dst_a * cb
            };
            [
                composite(source[0], backdrop[0], blended[0]),
                composite(source[1], backdrop[1], blended[1]),
                composite(source[2], backdrop[2], blended[2]),
                src_a + dst_a * (1.0 - src_a),
            ]
        };
        // A separable B(cb, cs) applies to each channel on its own.
        let separable = |blend: fn(f32, f32) -> f32| {
            advanced([
                blend(backdrop[0], source[0]),
                blend(backdrop[1], source[1]),
                blend(backdrop[2], source[2]),
            ])
        };

        // One arm per mode, with no wildcard, so a new mode has no formula
        // until it is given one here.
        let [out_r_pm, out_g_pm, out_b_pm, out_a] = match mode {
            // Exact identities, kept before premultiplication can underflow.
            BlendMode::Src => return *self,
            BlendMode::Dst => return dst,
            BlendMode::SrcOver => return self.blend_over(dst),
            BlendMode::DstOver => return dst.blend_over(*self),
            BlendMode::Clear => coverage(0.0, 0.0),
            BlendMode::SrcIn => coverage(dst_a, 0.0),
            BlendMode::DstIn => coverage(0.0, src_a),
            BlendMode::SrcOut => coverage(1.0 - dst_a, 0.0),
            BlendMode::DstOut => coverage(0.0, 1.0 - src_a),
            BlendMode::SrcAtop => coverage(dst_a, 1.0 - src_a),
            BlendMode::DstAtop => coverage(1.0 - dst_a, src_a),
            BlendMode::Xor => coverage(1.0 - dst_a, 1.0 - src_a),
            BlendMode::Plus => coverage(1.0, 1.0),
            // Modulate is the component-wise product of the premultiplied
            // colors (Skia `kModulate`): r = s * d on every channel.
            BlendMode::Modulate => [
                src_pm[0] * dst_pm[0],
                src_pm[1] * dst_pm[1],
                src_pm[2] * dst_pm[2],
                src_a * dst_a,
            ],
            BlendMode::Multiply => separable(|cb, cs| cb * cs),
            BlendMode::Screen => separable(|cb, cs| cb + cs - cb * cs),
            // overlay(cb, cs) == hardlight(cs, cb).
            BlendMode::Overlay => separable(|cb, cs| hard_light(cs, cb)),
            BlendMode::Darken => separable(f32::min),
            BlendMode::Lighten => separable(f32::max),
            BlendMode::ColorDodge => separable(color_dodge),
            BlendMode::ColorBurn => separable(color_burn),
            BlendMode::HardLight => separable(hard_light),
            BlendMode::SoftLight => separable(soft_light),
            BlendMode::Difference => separable(|cb, cs| (cb - cs).abs()),
            BlendMode::Exclusion => separable(|cb, cs| cb + cs - 2.0 * cb * cs),
            BlendMode::Hue => advanced(set_lum(set_sat(source, sat(backdrop)), lum(backdrop))),
            BlendMode::Saturation => {
                advanced(set_lum(set_sat(backdrop, sat(source)), lum(backdrop)))
            }
            BlendMode::Color => advanced(set_lum(source, lum(backdrop))),
            BlendMode::Luminosity => advanced(set_lum(backdrop, lum(source))),
        };

        if out_a <= 0.0 {
            return Color::TRANSPARENT;
        }
        // Retain normalized precision; only explicit byte exports quantize.
        Color::from_rgba_f32_array([out_r_pm / out_a, out_g_pm / out_a, out_b_pm / out_a, out_a])
    }

    // ===== Common color constants =====

    /// Fully transparent (alpha = 0).
    pub const TRANSPARENT: Color = Color::rgba(0, 0, 0, 0);

    /// Black (0, 0, 0).
    pub const BLACK: Color = Color::rgb(0, 0, 0);

    /// White (255, 255, 255).
    pub const WHITE: Color = Color::rgb(255, 255, 255);

    /// Red (255, 0, 0).
    pub const RED: Color = Color::rgb(255, 0, 0);

    /// Green (0, 255, 0).
    pub const GREEN: Color = Color::rgb(0, 255, 0);

    /// Blue (0, 0, 255).
    pub const BLUE: Color = Color::rgb(0, 0, 255);

    /// Yellow (255, 255, 0).
    pub const YELLOW: Color = Color::rgb(255, 255, 0);

    /// Cyan (0, 255, 255).
    pub const CYAN: Color = Color::rgb(0, 255, 255);

    /// Magenta (255, 0, 255).
    pub const MAGENTA: Color = Color::rgb(255, 0, 255);

    /// Gray (128, 128, 128).
    pub const GRAY: Color = Color::rgb(128, 128, 128);

    /// Light gray (192, 192, 192).
    pub const LIGHT_GRAY: Color = Color::rgb(192, 192, 192);

    /// Dark gray (64, 64, 64).
    pub const DARK_GRAY: Color = Color::rgb(64, 64, 64);

    // Material Design colors will be added in future commits
}

// ===== Transfer functions (IEC 61966-2-1 sRGB ↔ linear) =====

/// sRGB electro-optical transfer function: gamma-encoded → linear light.
///
/// Applies the IEC 61966-2-1 piecewise formula to a single channel `c`
/// (straight sRGB), mirrored through zero for an extended channel below `0.0`
/// (CSS Color 4), so `[0, 1]` maps onto `[0, 1]` and the sign is kept.
///
/// Used by [`Color::luminance`] and the GPU gamma `ColorFilter`'s CPU oracle.
///
/// # Examples
/// ```
/// use flui_painting::styling::srgb_to_linear;
/// assert!((srgb_to_linear(0.0) - 0.0).abs() < 1e-6);
/// assert!((srgb_to_linear(1.0) - 1.0).abs() < 1e-6);
/// ```
#[inline]
#[must_use]
pub fn srgb_to_linear(c: f32) -> f32 {
    let magnitude = c.abs();
    let linear = if magnitude <= 0.040_45 {
        magnitude / 12.92
    } else {
        ((magnitude + 0.055) / 1.055).powf(2.4)
    };
    linear.copysign(c)
}

/// Linear-light → sRGB opto-electronic transfer function (inverse of
/// [`srgb_to_linear`]).
///
/// Applies the IEC 61966-2-1 piecewise formula to a single linearized channel
/// `c`, mirrored through zero below `0.0` as [`srgb_to_linear`] is, so `[0, 1]`
/// maps onto `[0, 1]` and the sign is kept.
///
/// Also available to CPU oracles for the GPU gamma `ColorFilter`.
///
/// # Examples
/// ```
/// use flui_painting::styling::linear_to_srgb;
/// assert!((linear_to_srgb(0.0) - 0.0).abs() < 1e-6);
/// assert!((linear_to_srgb(1.0) - 1.0).abs() < 1e-6);
/// assert!((linear_to_srgb(-1.0) + 1.0).abs() < 1e-6);
/// ```
#[inline]
#[must_use]
pub fn linear_to_srgb(c: f32) -> f32 {
    let magnitude = c.abs();
    let encoded = if magnitude <= 0.003_130_8 {
        12.92 * magnitude
    } else {
        1.055 * magnitude.powf(1.0 / 2.4) - 0.055
    };
    encoded.copysign(c)
}

// ===== Blend-mode evaluation helpers (used by `Color::blend`) =====

// The W3C separable blend functions `B(cb, cs)` for one channel take the
// backdrop `cb` and the source `cs`, both straight, in `[0, 1]`.

/// W3C `ColorDodge(cb, cs)`: brighten the backdrop to reflect the source.
fn color_dodge(cb: f32, cs: f32) -> f32 {
    if cb <= 0.0 {
        0.0
    } else if cs >= 1.0 {
        1.0
    } else {
        (cb / (1.0 - cs)).min(1.0)
    }
}

/// W3C `ColorBurn(cb, cs)`: darken the backdrop to reflect the source.
fn color_burn(cb: f32, cs: f32) -> f32 {
    if cb >= 1.0 {
        1.0
    } else if cs <= 0.0 {
        0.0
    } else {
        1.0 - ((1.0 - cb) / cs).min(1.0)
    }
}

/// W3C `SoftLight(cb, cs)`: darken or lighten depending on the source.
fn soft_light(cb: f32, cs: f32) -> f32 {
    if cs <= 0.5 {
        cb - (1.0 - 2.0 * cs) * cb * (1.0 - cb)
    } else {
        let d = if cb <= 0.25 {
            ((16.0 * cb - 12.0) * cb + 4.0) * cb
        } else {
            cb.sqrt()
        };
        cb + (2.0 * cs - 1.0) * (d - cb)
    }
}

/// W3C `HardLight(cb, cs)`: multiply for a dark source, screen for a light one.
/// Also the kernel of `Overlay` with the arguments swapped.
fn hard_light(cb: f32, cs: f32) -> f32 {
    if cs <= 0.5 {
        2.0 * cb * cs
    } else {
        1.0 - 2.0 * (1.0 - cb) * (1.0 - cs)
    }
}

/// Luminosity of an RGB triple (W3C `Lum`).
fn lum(c: [f32; 3]) -> f32 {
    0.3 * c[0] + 0.59 * c[1] + 0.11 * c[2]
}

/// Clip an RGB triple back into `[0, 1]` while preserving its luminosity
/// (W3C `ClipColor`). The epsilon guards avoid a `0/0` when all channels are
/// equal (a degenerate triple has nothing to scale).
fn clip_color(c: [f32; 3]) -> [f32; 3] {
    let l = lum(c);
    let n = c[0].min(c[1]).min(c[2]);
    let x = c[0].max(c[1]).max(c[2]);
    let mut out = c;
    if n < 0.0 && (l - n).abs() > f32::EPSILON {
        for ch in &mut out {
            *ch = l + (*ch - l) * l / (l - n);
        }
    }
    if x > 1.0 && (x - l).abs() > f32::EPSILON {
        for ch in &mut out {
            *ch = l + (*ch - l) * (1.0 - l) / (x - l);
        }
    }
    out
}

/// Shift an RGB triple to the target luminosity `l` (W3C `SetLum`).
fn set_lum(c: [f32; 3], l: f32) -> [f32; 3] {
    let d = l - lum(c);
    clip_color([c[0] + d, c[1] + d, c[2] + d])
}

/// Saturation of an RGB triple (W3C `Sat`): max channel minus min channel.
fn sat(c: [f32; 3]) -> f32 {
    c[0].max(c[1]).max(c[2]) - c[0].min(c[1]).min(c[2])
}

/// Rescale an RGB triple to the target saturation `s` (W3C `SetSat`), keeping
/// the relative channel ordering. A flat triple (max == min) collapses to black.
fn set_sat(c: [f32; 3], s: f32) -> [f32; 3] {
    let mut idx = [0usize, 1, 2];
    idx.sort_by(|&a, &b| c[a].total_cmp(&c[b]));
    let (i_min, i_mid, i_max) = (idx[0], idx[1], idx[2]);
    let mut out = [0.0f32; 3];
    if c[i_max] > c[i_min] {
        out[i_mid] = (c[i_mid] - c[i_min]) * s / (c[i_max] - c[i_min]);
        out[i_max] = s;
    }
    out
}

impl Default for Color {
    #[inline]
    fn default() -> Self {
        Color::TRANSPARENT
    }
}

// ===== Conversions =====

impl From<(u8, u8, u8)> for Color {
    #[inline]
    fn from((r, g, b): (u8, u8, u8)) -> Self {
        Color::rgb(r, g, b)
    }
}

impl From<(u8, u8, u8, u8)> for Color {
    #[inline]
    fn from((r, g, b, a): (u8, u8, u8, u8)) -> Self {
        Color::rgba(r, g, b, a)
    }
}

impl From<[u8; 3]> for Color {
    #[inline]
    fn from([r, g, b]: [u8; 3]) -> Self {
        Color::rgb(r, g, b)
    }
}

impl From<[u8; 4]> for Color {
    #[inline]
    fn from([r, g, b, a]: [u8; 4]) -> Self {
        Color::rgba(r, g, b, a)
    }
}

// ===== Approximate equality =====

impl flui_foundation::geometry::ApproxEq for Color {
    /// Default epsilon for color comparison (approximately 1/255).
    ///
    /// Includes one normalized f32 rounding unit so adjacent byte-authored
    /// channels remain within the promised one-byte tolerance. An explicitly
    /// supplied epsilon is used exactly, without this allowance.
    const DEFAULT_EPSILON: f64 = 1.0 / 255.0 + f32::EPSILON as f64;

    /// Compares colors in normalized f32 space with epsilon tolerance.
    ///
    /// This is useful when comparing colors that have been converted through
    /// different color spaces or undergone floating-point calculations.
    ///
    /// # Examples
    ///
    /// ```
    /// use flui_painting::styling::Color;
    /// use flui_foundation::geometry::ApproxEq;
    ///
    /// let c1 = Color::rgb(100, 150, 200);
    /// let c2 = Color::rgb(100, 150, 200);
    /// let c3 = Color::rgb(100, 151, 200); // 1 unit difference
    ///
    /// assert!(c1.approx_eq(&c2));
    /// assert!(c1.approx_eq(&c3)); // Within default epsilon
    /// ```
    #[inline]
    fn approx_eq_eps(&self, other: &Self, epsilon: f64) -> bool {
        // Compare the stored normalized values, independently of byte exports.
        let within = |x: f32, y: f32| (f64::from(x) - f64::from(y)).abs() <= epsilon;
        within(self.r, other.r)
            && within(self.g, other.g)
            && within(self.b, other.b)
            && within(self.a, other.a)
    }
}

// ===== Error types =====

/// Error returned by [`Color::from_hex`] when parsing a hex color string
/// fails.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ParseColorError {
    /// Invalid hex string format
    InvalidHex,
    /// Invalid string length (must be 6 or 8 characters)
    InvalidLength,
}

impl std::fmt::Display for ParseColorError {
    #[inline]
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ParseColorError::InvalidHex => write!(f, "Invalid hex color format"),
            ParseColorError::InvalidLength => {
                write!(f, "Invalid hex color length (expected 6 or 8 characters)")
            }
        }
    }
}

impl std::error::Error for ParseColorError {}

// ===== Tests =====

// ===== Wide-Gamut (Display P3) & Extended Linear HDR =====

/// Extended-range linear-light RGBA color (`1.0` = SDR reference white; values
/// above `1.0` represent HDR specular or emissive headroom).
#[derive(Copy, Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct LinearRgba {
    r: f32,
    g: f32,
    b: f32,
    a: f32,
}

#[cfg(feature = "serde")]
impl<'de> serde::Deserialize<'de> for LinearRgba {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        struct LinearRgbaWire {
            r: f32,
            g: f32,
            b: f32,
            a: f32,
        }
        let wire = LinearRgbaWire::deserialize(deserializer)?;
        if !wire.r.is_finite()
            || !wire.g.is_finite()
            || !wire.b.is_finite()
            || !wire.a.is_finite()
            || !(0.0..=1.0).contains(&wire.a)
        {
            return Err(serde::de::Error::custom(
                "LinearRgba channels must be finite with alpha in 0.0..=1.0",
            ));
        }
        Ok(Self::from_linear_rgba(wire.r, wire.g, wire.b, wire.a))
    }
}

impl LinearRgba {
    /// Creates an extended-range linear-light sRGB color, clamping non-finite
    /// values to `0.0` and alpha to `0.0..=1.0`.
    #[must_use]
    pub fn from_linear_rgba(r: f32, g: f32, b: f32, a: f32) -> Self {
        let clean = |v: f32| if v.is_finite() { v + 0.0 } else { 0.0 };
        Self {
            r: clean(r),
            g: clean(g),
            b: clean(b),
            a: normalized(a),
        }
    }

    /// Creates a `LinearRgba` from sRGB-encoded [`Color`] scaled by linear `exposure`
    /// (`1.0` = SDR white, `> 1.0` = HDR boost).
    #[must_use]
    pub fn from_srgb(color: Color, exposure: f32) -> Self {
        let exp = if exposure.is_finite() && exposure > 0.0 {
            exposure
        } else {
            0.0
        };
        let [r, g, b, a] = color.to_rgba_f32_array();
        Self::from_linear_rgba(
            srgb_to_linear(r) * exp,
            srgb_to_linear(g) * exp,
            srgb_to_linear(b) * exp,
            a,
        )
    }

    /// Creates a `LinearRgba` from sRGB-transfer `Display P3` components, keeping
    /// out-of-sRGB-gamut negative/super-unity linear sRGB primaries intact for
    /// `Rgba16Float` wide-gamut / HDR surfaces.
    #[must_use]
    #[expect(
        clippy::cast_possible_truncation,
        reason = "the converted channels narrow to the f32 a LinearRgba stores"
    )]
    pub fn from_display_p3(r: f32, g: f32, b: f32, a: f32) -> Self {
        let clean = |v: f32| if v.is_finite() { f64::from(v) } else { 0.0 };
        let linear_p3 = [r, g, b].map(|channel| decode_srgb_extended(clean(channel)));
        let [lr, lg, lb] = DISPLAY_P3_TO_SRGB.map(|[from_r, from_g, from_b]| {
            (from_r * linear_p3[0] + from_g * linear_p3[1] + from_b * linear_p3[2]) as f32
        });
        Self::from_linear_rgba(lr, lg, lb, a)
    }

    /// Straight-alpha linear-light sRGB components `[r, g, b, a]`.
    #[must_use]
    #[inline]
    pub const fn to_linear_rgba(self) -> [f32; 4] {
        [self.r, self.g, self.b, self.a]
    }

    /// Extended-range sRGB-transfer components `[r, g, b, a]` suitable for FLUI's
    /// `Rgba16Float` working target before `present_transform` tone/gamut mapping.
    #[must_use]
    pub fn to_extended_srgb_rgba(self) -> [f32; 4] {
        [
            linear_to_srgb(self.r),
            linear_to_srgb(self.g),
            linear_to_srgb(self.b),
            self.a,
        ]
    }

    /// Tone-maps highlights above `1.0` toward `headroom` and clamps into SDR [`Color`].
    #[must_use]
    pub fn tone_map_to_sdr(self, headroom: f32) -> Color {
        let peak = self.r.max(self.g).max(self.b);
        let mapped = if peak <= 1.0 {
            [self.r, self.g, self.b]
        } else if headroom.is_nan() || headroom <= 1.0 {
            let s = 1.0 / peak;
            [self.r * s, self.g * s, self.b * s]
        } else if !headroom.is_finite() {
            // Infinite positive headroom: `lim_{room -> inf} (1 + room * ((peak - 1)/room) / (1 + 0)) = peak`,
            // which SDR output clamps per-channel at 1.0.
            [self.r.min(1.0), self.g.min(1.0), self.b.min(1.0)]
        } else {
            let room = headroom - 1.0;
            let x = (peak - 1.0) / room;
            let target = 1.0 + room * x / (1.0 + x);
            let s = target / peak;
            [self.r * s, self.g * s, self.b * s]
        };
        Color::from_rgba_f32_array([
            normalized(linear_to_srgb(mapped[0].max(0.0))),
            normalized(linear_to_srgb(mapped[1].max(0.0))),
            normalized(linear_to_srgb(mapped[2].max(0.0))),
            self.a,
        ])
    }
}

impl Color {
    /// Converts this colour into Display P3 (sRGB transfer, D65 white) `[r, g, b, a]`,
    /// the inverse of [`Color::display_p3`]: a colour inside sRGB lands inside
    /// `0.0..=1.0`, and an extended one keeps its sign outside it.
    #[must_use]
    pub fn to_display_p3(self) -> [f32; 4] {
        let [r, g, b] = convert_primaries([self.r, self.g, self.b], &SRGB_TO_DISPLAY_P3);
        [r, g, b, self.a]
    }
}

// ===== Inspection =====

/// A colour describes itself by its channels (ADR-0242), and prints as `#RRGGBB[AA]`.
impl flui_foundation::inspect::ToValue for Color {
    fn to_value(&self) -> flui_foundation::inspect::Value<'_> {
        flui_foundation::inspect::Value::Color(flui_foundation::inspect::Rgba::new(
            self.r, self.g, self.b, self.a,
        ))
    }
}
