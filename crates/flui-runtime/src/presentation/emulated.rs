//! The user's preferences as set for one window in the host's place (ADR-0605).
//!
//! What is set lies over what the host reports, field by field, and under the application's own
//! motion policy. The host's reports are kept as they come, so whatever ends the emulation shows
//! the latest of them and restores nothing.

use std::cell::Cell;

use flui_platform::{Brightness, MotionPreference};

/// The preferences set for a window in its host's place. A field left out is the host's.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct EmulatedPreferences {
    /// The user's text-size multiplier, finite and positive.
    pub(crate) text_scale: Option<f64>,
    pub(crate) brightness: Option<Brightness>,
    pub(crate) motion: Option<MotionPreference>,
    pub(crate) high_contrast: Option<bool>,
}

impl EmulatedPreferences {
    /// Whether every preference is the host's.
    pub(crate) fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// What a window emulates, over the one preference no other record of the host keeps: the
/// brightness is an observation of the window, not a preference of the system.
#[derive(Debug, Default)]
pub(crate) struct Emulation {
    set: Cell<EmulatedPreferences>,
    host_brightness: Cell<Brightness>,
}

impl Emulation {
    /// What is set now.
    pub(crate) fn get(&self) -> EmulatedPreferences {
        self.set.get()
    }

    /// Sets `preferences` in place of what was set. Commits alone: the caller publishes what the
    /// window makes of them.
    pub(crate) fn set(&self, preferences: EmulatedPreferences) {
        self.set.set(preferences);
    }

    /// The host observed `brightness`: the one the window shows.
    pub(crate) fn observe_brightness(&self, brightness: Brightness) -> Brightness {
        self.host_brightness.set(brightness);
        self.brightness()
    }

    /// The brightness the window shows.
    pub(crate) fn brightness(&self) -> Brightness {
        self.get()
            .brightness
            .unwrap_or_else(|| self.host_brightness.get())
    }
}
