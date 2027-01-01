//! [`EmulatedSettings`]: the preferences a test sets for its window in the host's place.

use flui_platform::Brightness;
use flui_protocol::emulation::{EmulatedPreferences, InvalidTextScale, TextScale};
use flui_protocol::input_recording;
use flui_protocol::native_recording::Motion;

/// The user's preferences as [`Tester::emulate`](super::Tester::emulate) sets them for the window
/// under test. One left out is the host's.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct EmulatedSettings {
    text_scale: Option<f64>,
    others: EmulatedPreferences,
}

impl EmulatedSettings {
    /// Every preference is the host's.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Text `scale` times as large as authored: a number from 0.02 to 64 in steps of 0.01.
    #[must_use]
    pub const fn text_scale(mut self, scale: f64) -> Self {
        self.text_scale = Some(scale);
        self
    }

    /// The window's light or dark appearance.
    #[must_use]
    pub const fn brightness(mut self, brightness: Brightness) -> Self {
        self.others = self.others.brightness(match brightness {
            Brightness::Light => input_recording::Brightness::Light,
            Brightness::Dark => input_recording::Brightness::Dark,
        });
        self
    }

    /// The user's motion preference, under the application's own policy.
    #[must_use]
    pub const fn motion(mut self, motion: Motion) -> Self {
        self.others = self.others.motion(motion);
        self
    }

    /// Whether the user asks for high contrast.
    #[must_use]
    pub const fn high_contrast(mut self, high_contrast: bool) -> Self {
        self.others = self.others.high_contrast(high_contrast);
        self
    }

    /// The set as the protocol sends it.
    pub(super) fn to_wire(self) -> Result<EmulatedPreferences, InvalidTextScale> {
        Ok(match self.text_scale {
            Some(scale) => self.others.text_scale(TextScale::try_new(scale)?),
            None => self.others,
        })
    }
}
