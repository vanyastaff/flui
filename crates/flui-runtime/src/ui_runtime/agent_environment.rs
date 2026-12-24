//! What `window.environment` answers (ADR-0403 §6): the preferences the host observed, from the
//! snapshot it delivered, beside what the window's root made of them.
//!
//! The two sources stay apart in the answer. The snapshot's fields are `Option`, so a preference
//! nobody observed is absent; the root media query holds a value for each, and only the two the
//! application's own policy decides (motion and the text's sizing) are read from it.

use std::sync::Arc;

use flui_foundation::geometry::EdgeInsets;
use flui_painting::TextSizingKind;
use flui_platform::{Brightness, SystemPreferences};
use flui_protocol::geometry::LogicalInsets;
use flui_protocol::native_recording::Preferences;
use flui_protocol::tree::WindowId;
use flui_protocol::window::{Environment, MotionPolicy, TextSizing};
use flui_protocol::{input_recording, method, method::Method as _};

use super::UiRuntime;
use super::agent::AgentError;
use crate::agent::wire_platform;
use crate::presentation::PresentationState;
use crate::recording_wire::preferences_wire;

/// The environment of `window`, which presents `state`.
///
/// # Errors
///
/// [`AgentError::NotSupported`] when a preference or a policy holds a value the protocol has no
/// name for.
pub(super) fn read(
    runtime: &UiRuntime,
    state: &PresentationState,
    window: WindowId,
) -> Result<Environment, AgentError> {
    let media = state.media_query.snapshot();
    let mut environment = Environment::new(window, brightness_wire(media.platform_brightness));
    environment.platform = wire_platform(state.platform);
    environment.motion = match media.motion {
        flui_animation::MotionPolicy::Full => MotionPolicy::Full,
        flui_animation::MotionPolicy::Reduce => MotionPolicy::Reduce,
        _ => return Err(UNNAMED),
    };
    environment.text_sizing = match media.text_sizing.kind() {
        TextSizingKind::Fixed => TextSizing::Fixed,
        TextSizingKind::Linear(factor) => TextSizing::Linear { factor },
        TextSizingKind::Exact => TextSizing::Exact,
        _ => return Err(UNNAMED),
    };
    environment.view_insets = insets_wire(media.view_insets);
    environment.system_gesture_insets = insets_wire(media.system_gesture_insets);

    let observed = runtime
        .preferences
        .borrow()
        .as_ref()
        .map(|snapshot| Arc::clone(&snapshot.values));
    let Some(observed) = observed else {
        return Ok(environment);
    };
    // Taken apart whole: a preference added to the schema says here whether a window's widgets
    // are built in it. The haptics, the gestures and the wheel are the input's, and the energy
    // saver decides how often the host asks for a frame. The smoothing of text is the renderer's.
    let Preferences {
        text_scale,
        motion,
        high_contrast,
        haptics: _,
        energy_saver: _,
        text_weight,
        text_smoothing: _,
        locales,
        regional,
        gestures: _,
        wheel_vertical: _,
        wheel_horizontal_characters: _,
        accent_color,
        scroll_bar_visibility,
        scroll_track_click,
    } = preferences_wire(SystemPreferences::clone(&observed)).map_err(|_| UNNAMED)?;
    environment.text_scale = text_scale;
    environment.motion_preference = motion;
    environment.high_contrast = high_contrast;
    environment.text_weight = text_weight;
    environment.regional = regional;
    environment.accent_color = accent_color;
    environment.scroll_bar_visibility = scroll_bar_visibility;
    environment.scroll_track_click = scroll_track_click;
    Ok(match locales {
        Some(tags) => environment.locales(tags),
        None => environment,
    })
}

const UNNAMED: AgentError = AgentError::NotSupported {
    capability: method::WindowEnvironment::NAME,
    reason: "a preference holds a value this build's protocol has no name for",
};

const fn brightness_wire(brightness: Brightness) -> input_recording::Brightness {
    match brightness {
        Brightness::Light => input_recording::Brightness::Light,
        Brightness::Dark => input_recording::Brightness::Dark,
    }
}

const fn insets_wire(insets: EdgeInsets) -> LogicalInsets {
    LogicalInsets::new(insets.top, insets.right, insets.bottom, insets.left)
}
