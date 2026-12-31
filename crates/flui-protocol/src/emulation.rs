//! The user's preferences as a client sets them for one window in the host's place
//! (`emulation.set_preferences`, ADR-0605).
//!
//! What a client sets is laid over what the host reports, field by field, and under the policy of
//! the application. It is a hold of the client's lease: the window reads its host's latest report
//! again once the lease ends.

use std::fmt;

use crate::input_recording::Brightness;
use crate::native_recording::Motion;
use crate::tree::WindowId;

/// A factor every size of a window's text is multiplied by: a whole number of hundredths, from
/// 0.02 to 64, written as a JSON number such as `1.5`.
///
/// Hundredths are the finest step any system offers its user, and make two scales equal exactly
/// when they are the same one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TextScale(u16);

impl TextScale {
    /// The authored sizes as they are.
    pub const ONE: Self = Self(100);

    /// One and a half times the authored sizes.
    pub const ONE_AND_A_HALF: Self = Self(150);

    /// Twice the authored sizes.
    pub const DOUBLE: Self = Self(200);

    /// The smallest scale.
    pub const MIN: Self = Self(2);

    /// The largest scale.
    pub const MAX: Self = Self(6400);

    /// The scale `factor`.
    ///
    /// # Errors
    ///
    /// [`InvalidTextScale`] for a factor outside [`Self::MIN`] to [`Self::MAX`], one that is not
    /// finite and one that is no whole number of hundredths.
    pub fn try_new(factor: f64) -> Result<Self, InvalidTextScale> {
        let refused = InvalidTextScale(factor);
        if !(Self::MIN.get()..=Self::MAX.get()).contains(&factor) {
            return Err(refused);
        }
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "at most 6400 hundredths, checked above"
        )]
        let scale = Self((factor * 100.0).round() as u16);
        // The nearest double to a decimal is the one its hundredths divide to.
        if scale.get().to_bits() == factor.to_bits() {
            Ok(scale)
        } else {
            Err(refused)
        }
    }

    /// The factor.
    #[must_use]
    pub fn get(self) -> f64 {
        f64::from(self.0) / 100.0
    }
}

impl fmt::Display for TextScale {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.get().fmt(f)
    }
}

/// A factor that is no [`TextScale`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct InvalidTextScale(f64);

impl fmt::Display for InvalidTextScale {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "a text scale is a number from {} to {} in steps of 0.01, not {}",
            TextScale::MIN,
            TextScale::MAX,
            self.0
        )
    }
}

impl std::error::Error for InvalidTextScale {}

#[cfg(feature = "serde")]
impl serde::Serialize for TextScale {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_f64(self.get())
    }
}

#[cfg(feature = "serde")]
impl<'de> serde::Deserialize<'de> for TextScale {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let factor = <f64 as serde::Deserialize>::deserialize(deserializer)?;
        Self::try_new(factor).map_err(serde::de::Error::custom)
    }
}

#[cfg(feature = "schemars")]
impl schemars::JsonSchema for TextScale {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "TextScale".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "description": "A factor every text size is multiplied by, in steps of 0.01",
            "type": "number",
            "minimum": 0.02,
            "maximum": 64
        })
    }
}

/// The preferences a client sets for a window. A field left out is the host's.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct EmulatedPreferences {
    /// The user's text-size multiplier.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub text_scale: Option<TextScale>,
    /// The window's light or dark appearance.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub brightness: Option<Brightness>,
    /// The user's motion preference.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub motion: Option<Motion>,
    /// Whether the user asks for high contrast.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub high_contrast: Option<bool>,
}

impl EmulatedPreferences {
    /// Every preference is the host's.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            text_scale: None,
            brightness: None,
            motion: None,
            high_contrast: None,
        }
    }

    /// Whether every preference is the host's.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        *self == Self::new()
    }

    /// With text at `scale`.
    #[must_use]
    pub const fn text_scale(mut self, scale: TextScale) -> Self {
        self.text_scale = Some(scale);
        self
    }

    /// With the appearance `brightness`.
    #[must_use]
    pub const fn brightness(mut self, brightness: Brightness) -> Self {
        self.brightness = Some(brightness);
        self
    }

    /// With the motion preference `motion`.
    #[must_use]
    pub const fn motion(mut self, motion: Motion) -> Self {
        self.motion = Some(motion);
        self
    }

    /// With high contrast asked for or not.
    #[must_use]
    pub const fn high_contrast(mut self, high_contrast: bool) -> Self {
        self.high_contrast = Some(high_contrast);
        self
    }
}

/// `emulation.set_preferences`: the whole set the window is given in place of the one it had. The
/// empty set ends the emulation.
///
/// A field nobody knows is refused, here and in `preferences`: read as the empty set, a misspelled
/// one would end the emulation.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(deny_unknown_fields))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct EmulationParams {
    /// The window.
    pub window: WindowId,
    /// What it is given.
    #[cfg_attr(feature = "serde", serde(with = "AskedPreferences"))]
    #[cfg_attr(feature = "schemars", schemars(with = "AskedPreferences"))]
    pub preferences: EmulatedPreferences,
}

impl EmulationParams {
    /// `window` is given `preferences`.
    #[must_use]
    pub const fn new(window: WindowId, preferences: EmulatedPreferences) -> Self {
        Self {
            window,
            preferences,
        }
    }
}

/// [`EmulatedPreferences`] as a call writes them, where no unknown field passes. An answer that
/// holds them is read by [`EmulatedPreferences`] itself, which ignores the fields of a newer
/// application as every reader of the protocol does.
#[cfg(feature = "serde")]
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(remote = "EmulatedPreferences", deny_unknown_fields)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
struct AskedPreferences {
    /// The user's text-size multiplier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    text_scale: Option<TextScale>,
    /// The window's light or dark appearance.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    brightness: Option<Brightness>,
    /// The user's motion preference.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    motion: Option<Motion>,
    /// Whether the user asks for high contrast.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    high_contrast: Option<bool>,
}
