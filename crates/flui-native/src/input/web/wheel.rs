//! The DOM's wheel step. A `WheelEvent`'s deltas already point FLUI's way
//! (positive scrolls down and right), and `deltaMode` names their unit:
//! `DOM_DELTA_PIXEL` deltas are CSS, that is logical, pixels.
//! <https://w3c.github.io/uievents/#events-wheelevents>

#![forbid(unsafe_code)]

use flui_platform::input::pointer::{ScrollDelta, ScrollUnit};

use crate::input::scroll::{WheelAmount, wheel_step};

/// The step a `WheelEvent` with `delta_mode` and these deltas makes. A
/// mode the DOM may add later follows `DOM_DELTA_PIXEL`. `None` for a delta
/// that is not finite: the DOM names no phase to keep.
pub(crate) fn step(delta_mode: u32, delta_x: f64, delta_y: f64) -> Option<ScrollDelta> {
    let unit = match delta_mode {
        1 => ScrollUnit::Lines,
        2 => ScrollUnit::Pages,
        _ => ScrollUnit::Pixels,
    };
    wheel_step(
        None,
        unit,
        WheelAmount::offset(delta_x),
        WheelAmount::offset(delta_y),
    )
}
