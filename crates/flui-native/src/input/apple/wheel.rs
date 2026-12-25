//! AppKit's wheel step. An `NSEvent`'s `scrollingDeltaX` and
//! `scrollingDeltaY` move the content, in points when the device reports
//! `hasPreciseScrollingDeltas` (a trackpad, a precise mouse) and in lines
//! otherwise; they go through the one wheel rule.

#![forbid(unsafe_code)]

use flui_platform::input::pointer::{ScrollDelta, ScrollPhase, ScrollPrecision, ScrollUnit};

use crate::input::scroll::{WheelAmount, wheel_step};

/// The step and precision of a scroll event in `phase` whose deltas are
/// `scrolling_delta_x` and `scrolling_delta_y`, precise or not; `None` for
/// a wheel's step that is not finite.
pub(crate) fn step(
    phase: Option<ScrollPhase>,
    precise: bool,
    scrolling_delta_x: f64,
    scrolling_delta_y: f64,
) -> Option<(ScrollDelta, ScrollPrecision)> {
    let (unit, precision) = if precise {
        (ScrollUnit::Pixels, ScrollPrecision::Precise)
    } else {
        (ScrollUnit::Lines, ScrollPrecision::Notched)
    };
    let delta = wheel_step(
        phase,
        unit,
        WheelAmount::content(scrolling_delta_x),
        WheelAmount::content(scrolling_delta_y),
    )?;
    Some((delta, precision))
}

/// The step of a UIKit discrete scroll (a mouse wheel's notches), which
/// the pan recognizer reports as a translation in points. A translation that
/// did not change, as when UIKit's was not finite, turned no notch.
#[cfg(any(target_os = "ios", test))]
pub(crate) fn notched_points(dx: f64, dy: f64) -> Option<(ScrollDelta, ScrollPrecision)> {
    if dx == 0.0 && dy == 0.0 {
        return None;
    }
    let delta = wheel_step(
        None,
        ScrollUnit::Pixels,
        WheelAmount::content(dx),
        WheelAmount::content(dy),
    )?;
    Some((delta, ScrollPrecision::Notched))
}
