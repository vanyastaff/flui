//! What a window's widgets are built in: [`Environment`], which `window.environment` answers.

use crate::emulation::EmulatedPreferences;
use crate::geometry::LogicalInsets;
use crate::input_recording::Brightness;
use crate::native_recording::{
    Motion, Regional, ScrollBarVisibility, ScrollTrackClick, TextWeight,
};
use crate::session::Platform;
use crate::tree::WindowId;

/// What the runtime installs above a window's root (ADR-0403 §6): what the host observed of the
/// user's preferences, and what the application's own policy made of it.
///
/// A preference the host did not observe is absent, never the default the widgets fall back to:
/// "the user asked for no such thing" and "nobody looked" are two answers.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Environment {
    /// The window.
    pub window: WindowId,
    /// The platform whose conventions its widgets follow, where the app says.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub platform: Option<Platform>,
    /// The window's light or dark appearance.
    pub brightness: Brightness,
    /// Whether the user asked for high contrast.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub high_contrast: Option<bool>,
    /// The user's motion preference, before the application's override.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub motion_preference: Option<Motion>,
    /// The user's text-size multiplier, in `1/64..=64`.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub text_scale: Option<f64>,
    /// The user's text-weight request.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub text_weight: Option<TextWeight>,
    /// The user's languages as BCP 47 tags, the preferred one first: at most
    /// [`Self::MAX_LOCALES`]. An empty list with none left out was observed empty.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub locales: Option<Vec<String>>,
    /// How many languages were left out: those past [`Self::MAX_LOCALES`], and each whose tag is longer
    /// than [`Self::MAX_LOCALE_LEN`].
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "crate::skip::is_default")
    )]
    pub omitted_locales: u32,
    /// The user's regional formats.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub regional: Option<Box<Regional>>,
    /// The color the user chose to tint controls with: sRGB red, green, blue and alpha, each
    /// `0..=1`.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub accent_color: Option<[f32; 4]>,
    /// When the system shows a scroll bar.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub scroll_bar_visibility: Option<ScrollBarVisibility>,
    /// What a click in a scroll bar's track does.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub scroll_track_click: Option<ScrollTrackClick>,
    /// The motion policy the widgets read: the preference, with the application's override
    /// applied.
    pub motion: MotionPolicy,
    /// The authority that sizes the widgets' text, with the application's policy applied.
    pub text_sizing: TextSizing,
    /// What covers the window's edges, such as a docked software keyboard.
    pub view_insets: LogicalInsets,
    /// The edges where a system gesture takes precedence over the application's own drag.
    pub system_gesture_insets: LogicalInsets,
    /// The preferences the window's driver set in the place of the host's
    /// (`emulation.set_preferences`), as it set them; `None` while it set none. The fields above
    /// answer what the window was told, by the host or by the driver.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub emulated: Option<EmulatedPreferences>,
}

impl Environment {
    /// How many languages an answer names.
    pub const MAX_LOCALES: usize = 32;

    /// The longest tag an answer names, in bytes: past what any registered language, script, region and
    /// variant come to, and short of a private-use tag without end.
    pub const MAX_LOCALE_LEN: usize = 128;

    /// `window`'s environment in `brightness`, with nothing observed of the user's preferences,
    /// full motion, authored text sizes and no insets.
    #[must_use]
    pub const fn new(window: WindowId, brightness: Brightness) -> Self {
        Self {
            window,
            platform: None,
            brightness,
            high_contrast: None,
            motion_preference: None,
            text_scale: None,
            text_weight: None,
            locales: None,
            omitted_locales: 0,
            regional: None,
            accent_color: None,
            scroll_bar_visibility: None,
            scroll_track_click: None,
            motion: MotionPolicy::Full,
            text_sizing: TextSizing::Fixed,
            view_insets: LogicalInsets::new(0.0, 0.0, 0.0, 0.0),
            system_gesture_insets: LogicalInsets::new(0.0, 0.0, 0.0, 0.0),
            emulated: None,
        }
    }

    /// The user's languages `tags`, the preferred one first: the first [`Self::MAX_LOCALES`] of
    /// them, and how many were left out. A tag longer than [`Self::MAX_LOCALE_LEN`] is left out whole:
    /// cut, it would name another language.
    #[must_use]
    pub fn locales(mut self, tags: impl IntoIterator<Item = String>) -> Self {
        let mut named = Vec::new();
        self.omitted_locales = 0;
        for tag in tags {
            if named.len() < Self::MAX_LOCALES && tag.len() <= Self::MAX_LOCALE_LEN {
                named.push(tag);
            } else {
                self.omitted_locales = self.omitted_locales.saturating_add(1);
            }
        }
        self.locales = Some(named);
        self
    }
}

vocabulary! {
    /// The motion policy a window's widgets read. Not
    /// [`Motion`], which is the user's preference before the
    /// application's override.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    #[cfg_attr(
        feature = "serde",
        derive(serde::Serialize, serde::Deserialize),
        serde(rename_all = "snake_case")
    )]
    #[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
    pub enum MotionPolicy {
        /// Animations play.
        Full => "full",
        /// Animations end at once, and a widget chooses its static composition.
        Reduce => "reduce",
    }
}

/// The authority that sizes a window's text.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(tag = "kind", rename_all = "snake_case")
)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum TextSizing {
    /// Authored sizes are used as they are.
    Fixed,
    /// Every size is multiplied by one factor.
    Linear {
        /// The factor.
        factor: f64,
    },
    /// The platform answers each size by itself: there is no one factor.
    Exact,
}
