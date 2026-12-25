//! HSL and HSV color space representations.
//!
//! These color spaces provide alternative ways to work with colors,
//! making it easier to adjust properties like brightness, saturation, and hue.

use super::color::Color;

/// A color in the HSL (hue, saturation, lightness) color space.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[doc(alias = "HSLColor")]
#[expect(
    clippy::exhaustive_structs,
    reason = "the colour space has three channels, and an alpha"
)]
pub struct HslColor {
    /// Hue in degrees (0.0-360.0).
    pub hue: f32,
    /// Saturation (0.0-1.0).
    pub saturation: f32,
    /// Lightness (0.0-1.0).
    pub lightness: f32,
    /// Alpha/opacity (0.0-1.0).
    pub alpha: f32,
}

impl HslColor {
    /// Creates a new HSL color.
    ///
    /// Values are clamped/wrapped to valid ranges:
    /// - hue: wrapped to 0-360 (handles negative values correctly)
    /// - saturation, lightness, alpha: clamped to 0-1
    #[inline]
    #[must_use]
    pub fn new(hue: f32, saturation: f32, lightness: f32, alpha: f32) -> Self {
        Self {
            hue: hue.rem_euclid(360.0), // Correctly wraps negative hues
            saturation: saturation.clamp(0.0, 1.0),
            lightness: lightness.clamp(0.0, 1.0),
            alpha: alpha.clamp(0.0, 1.0),
        }
    }

    /// Returns a copy with adjusted lightness.
    #[inline]
    #[must_use]
    pub fn with_lightness(&self, lightness: f32) -> Self {
        Self::new(self.hue, self.saturation, lightness, self.alpha)
    }

    /// Returns a copy with adjusted saturation.
    #[inline]
    #[must_use]
    pub fn with_saturation(&self, saturation: f32) -> Self {
        Self::new(self.hue, saturation, self.lightness, self.alpha)
    }

    /// Returns a copy with adjusted hue.
    #[inline]
    #[must_use]
    pub fn with_hue(&self, hue: f32) -> Self {
        Self::new(hue, self.saturation, self.lightness, self.alpha)
    }

    /// Returns a copy with adjusted alpha.
    #[inline]
    #[must_use]
    pub fn with_alpha(&self, alpha: f32) -> Self {
        Self::new(self.hue, self.saturation, self.lightness, alpha)
    }
}

impl From<Color> for HslColor {
    #[inline]
    #[expect(
        clippy::manual_midpoint,
        reason = "the sum of two channels is divided by two to mirror the HSL lightness formula"
    )]
    fn from(color: Color) -> Self {
        // HSL and HSV are defined in sRGB: an extended colour clips first (ADR-0470 §1).
        let [r, g, b, a] = color.clipped_rgba();

        let max = r.max(g).max(b);
        let min = r.min(g).min(b);
        let delta = max - min;

        let lightness = (max + min) / 2.0;

        let saturation = if delta == 0.0 {
            0.0
        } else {
            delta / (1.0 - (2.0 * lightness - 1.0).abs())
        };

        let hue = if delta == 0.0 {
            0.0
        } else if max == r {
            60.0 * (((g - b) / delta) % 6.0)
        } else if max == g {
            60.0 * (((b - r) / delta) + 2.0)
        } else {
            60.0 * (((r - g) / delta) + 4.0)
        };

        // `% 6.0` leaves the red sector negative below 0°; `new` wraps it.
        Self::new(hue, saturation, lightness, a)
    }
}

impl From<HslColor> for Color {
    #[inline]
    fn from(hsl: HslColor) -> Self {
        let c = (1.0 - (2.0 * hsl.lightness - 1.0).abs()) * hsl.saturation;
        let x = c * (1.0 - ((hsl.hue / 60.0) % 2.0 - 1.0).abs());
        let m = hsl.lightness - c / 2.0;

        let (r, g, b) = if hsl.hue < 60.0 {
            (c, x, 0.0)
        } else if hsl.hue < 120.0 {
            (x, c, 0.0)
        } else if hsl.hue < 180.0 {
            (0.0, c, x)
        } else if hsl.hue < 240.0 {
            (0.0, x, c)
        } else if hsl.hue < 300.0 {
            (x, 0.0, c)
        } else {
            (c, 0.0, x)
        };

        // Preserve normalized channels until an explicit byte export.
        Color::from_rgba_f32_array([r + m, g + m, b + m, hsl.alpha])
    }
}

/// A color in the HSV (hue, saturation, value) color space.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[doc(alias = "HSVColor")]
#[expect(
    clippy::exhaustive_structs,
    reason = "the colour space has three channels, and an alpha"
)]
pub struct HsvColor {
    /// Hue in degrees (0.0-360.0).
    pub hue: f32,
    /// Saturation (0.0-1.0).
    pub saturation: f32,
    /// Value/Brightness (0.0-1.0).
    pub value: f32,
    /// Alpha/opacity (0.0-1.0).
    pub alpha: f32,
}

impl HsvColor {
    /// Creates a new HSV color.
    ///
    /// Values are clamped/wrapped to valid ranges:
    /// - hue: wrapped to 0-360 (handles negative values correctly)
    /// - saturation, value, alpha: clamped to 0-1
    #[inline]
    #[must_use]
    pub fn new(hue: f32, saturation: f32, value: f32, alpha: f32) -> Self {
        Self {
            hue: hue.rem_euclid(360.0), // Correctly wraps negative hues
            saturation: saturation.clamp(0.0, 1.0),
            value: value.clamp(0.0, 1.0),
            alpha: alpha.clamp(0.0, 1.0),
        }
    }

    /// Returns a copy with adjusted value/brightness.
    #[inline]
    #[must_use]
    pub fn with_value(&self, value: f32) -> Self {
        Self::new(self.hue, self.saturation, value, self.alpha)
    }

    /// Returns a copy with adjusted saturation.
    #[inline]
    #[must_use]
    pub fn with_saturation(&self, saturation: f32) -> Self {
        Self::new(self.hue, saturation, self.value, self.alpha)
    }

    /// Returns a copy with adjusted hue.
    #[inline]
    #[must_use]
    pub fn with_hue(&self, hue: f32) -> Self {
        Self::new(hue, self.saturation, self.value, self.alpha)
    }

    /// Returns a copy with adjusted alpha.
    #[inline]
    #[must_use]
    pub fn with_alpha(&self, alpha: f32) -> Self {
        Self::new(self.hue, self.saturation, self.value, alpha)
    }
}

impl From<Color> for HsvColor {
    #[inline]
    fn from(color: Color) -> Self {
        // HSL and HSV are defined in sRGB: an extended colour clips first (ADR-0470 §1).
        let [r, g, b, a] = color.clipped_rgba();

        let max = r.max(g).max(b);
        let min = r.min(g).min(b);
        let delta = max - min;

        let value = max;
        let saturation = if max == 0.0 { 0.0 } else { delta / max };

        let hue = if delta == 0.0 {
            0.0
        } else if max == r {
            60.0 * (((g - b) / delta) % 6.0)
        } else if max == g {
            60.0 * (((b - r) / delta) + 2.0)
        } else {
            60.0 * (((r - g) / delta) + 4.0)
        };

        // `% 6.0` leaves the red sector negative below 0°; `new` wraps it.
        Self::new(hue, saturation, value, a)
    }
}

impl From<HsvColor> for Color {
    #[inline]
    fn from(hsv: HsvColor) -> Self {
        let c = hsv.value * hsv.saturation;
        let x = c * (1.0 - ((hsv.hue / 60.0) % 2.0 - 1.0).abs());
        let m = hsv.value - c;

        let (r, g, b) = if hsv.hue < 60.0 {
            (c, x, 0.0)
        } else if hsv.hue < 120.0 {
            (x, c, 0.0)
        } else if hsv.hue < 180.0 {
            (0.0, c, x)
        } else if hsv.hue < 240.0 {
            (0.0, x, c)
        } else if hsv.hue < 300.0 {
            (x, 0.0, c)
        } else {
            (c, 0.0, x)
        };

        // Preserve normalized channels until an explicit byte export.
        Color::from_rgba_f32_array([r + m, g + m, b + m, hsv.alpha])
    }
}

/// The hue `t` of the way from `from` to `to` along the shorter arc of the
/// colour wheel, in `0.0..360.0`. Between two hues past either end the hue
/// keeps turning the same way and wraps; a half turn goes up the wheel, so
/// 0° to 180° passes 90° and 180° to 0° passes 270°.
///
/// A hue is powerless where its colour has none (a grey, black or white;
/// CSS Color 4 §12.4 calls such a component powerless), so a powerless end
/// takes the other end's hue, which then holds for every `t`. Two powerless
/// ends interpolate their stored hues. Flutter's `_lerpHue`
/// (`flutter/flutter@3.50.1` `packages/flutter/lib/src/painting/colors.dart:30-38`)
/// has no such rule: a grey stores 0°, so grey to blue turns from red
/// through magenta.
fn lerp_hue(from: HueEnd, to: HueEnd, t: f64) -> f32 {
    let (from, to) = match (from.powerless, to.powerless) {
        (true, false) => (to.hue, to.hue),
        (false, true) => (from.hue, from.hue),
        _ => (from.hue, to.hue),
    };
    // The fields are public, so a hue may lie several turns outside 0..360.
    let mut delta = (f64::from(to) - f64::from(from)).rem_euclid(360.0);
    if delta > 180.0 {
        delta -= 360.0;
    }
    #[expect(
        clippy::cast_possible_truncation,
        reason = "a hue wrapped into 0..360 fits f32"
    )]
    let hue = delta.mul_add(t, f64::from(from)).rem_euclid(360.0) as f32;
    // `rem_euclid` of a value just below zero rounds up to 360.0 in f32.
    if hue >= 360.0 { 0.0 } else { hue }
}

/// One end of a hue interpolation: its hue and whether that hue means anything.
#[derive(Clone, Copy)]
struct HueEnd {
    hue: f32,
    powerless: bool,
}

impl HueEnd {
    /// An HSL colour has no hue at zero saturation, at black and at white.
    fn of_hsl(color: &HslColor) -> Self {
        Self {
            hue: color.hue,
            powerless: color.saturation <= 0.0 || color.lightness <= 0.0 || color.lightness >= 1.0,
        }
    }

    /// An HSV colour has no hue at zero saturation and at black.
    fn of_hsv(color: &HsvColor) -> Self {
        Self {
            hue: color.hue,
            powerless: color.saturation <= 0.0 || color.value <= 0.0,
        }
    }
}

/// A channel `t` of the way from `from` to `to`, kept in `0.0..=1.0` where `t`
/// overshoots.
#[expect(
    clippy::cast_possible_truncation,
    reason = "a channel clamped into 0..=1 fits f32"
)]
fn lerp_unit(from: f32, to: f32, t: f64) -> f32 {
    let (from, to) = (f64::from(from), f64::from(to));
    (to - from).mul_add(t, from).clamp(0.0, 1.0) as f32
}

/// Interpolates hue along the shorter arc and saturation, lightness and
/// alpha linearly; a grey, black or white end takes the other end's hue.
///
/// `t` outside `0.0..=1.0` keeps turning the hue, which wraps (a colourless
/// end holds it), and the other channels saturate at `0.0` and `1.0`.
/// `t == 0.0` and `t == 1.0` return the ends exactly, and a NaN `t` returns
/// `self`, as `Color` does.
impl flui_foundation::geometry::Lerp for HslColor {
    #[expect(clippy::float_cmp, reason = "the two endpoints are exactly 0 and 1")]
    fn lerp_to(&self, other: &Self, t: f64) -> Self {
        if t == 0.0 || t.is_nan() {
            return *self;
        }
        if t == 1.0 {
            return *other;
        }
        Self {
            hue: lerp_hue(HueEnd::of_hsl(self), HueEnd::of_hsl(other), t),
            saturation: lerp_unit(self.saturation, other.saturation, t),
            lightness: lerp_unit(self.lightness, other.lightness, t),
            alpha: lerp_unit(self.alpha, other.alpha, t),
        }
    }
}

/// Interpolates hue along the shorter arc and saturation, value and alpha
/// linearly; a grey or black end takes the other end's hue.
///
/// `t` outside `0.0..=1.0` keeps turning the hue, which wraps (a colourless
/// end holds it), and the other channels saturate at `0.0` and `1.0`.
/// `t == 0.0` and `t == 1.0` return the ends exactly, and a NaN `t` returns
/// `self`, as `Color` does.
impl flui_foundation::geometry::Lerp for HsvColor {
    #[expect(clippy::float_cmp, reason = "the two endpoints are exactly 0 and 1")]
    fn lerp_to(&self, other: &Self, t: f64) -> Self {
        if t == 0.0 || t.is_nan() {
            return *self;
        }
        if t == 1.0 {
            return *other;
        }
        Self {
            hue: lerp_hue(HueEnd::of_hsv(self), HueEnd::of_hsv(other), t),
            saturation: lerp_unit(self.saturation, other.saturation, t),
            value: lerp_unit(self.value, other.value, t),
            alpha: lerp_unit(self.alpha, other.alpha, t),
        }
    }
}
