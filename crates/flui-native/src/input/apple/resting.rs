//! Fingers resting on a trackpad, as AppKit's scroll phases tell it. Two
//! fingers that touch send a scroll in `NSEventPhaseMayBegin` with no
//! momentum: a hold begins. If they lift without moving, AppKit sends
//! `NSEventPhaseCancelled` for a scroll that never began: the hold ends.
//! If they move, the scroll's `NSEventPhaseBegan` cancels the hold, and
//! the scroll goes on as a scroll.

#![forbid(unsafe_code)]

use flui_platform::input::pointer::TouchpadHoldPhase;

/// A scroll event's finger phase, as far as a hold reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FingerPhase {
    /// `NSEventPhaseMayBegin`.
    MayBegin,
    /// `NSEventPhaseBegan`.
    Began,
    /// `NSEventPhaseCancelled`.
    Cancelled,
    /// Any other phase, `NSEventPhaseNone` included.
    Other,
}

/// What a scroll event does to a hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct HoldStep {
    /// The hold event it makes, if any.
    pub(crate) hold: Option<TouchpadHoldPhase>,
    /// Whether the event is the hold's alone, and no scroll.
    pub(crate) consumed: bool,
}

/// Whether fingers rest on the trackpad now.
#[derive(Debug, Default)]
pub(crate) struct RestingFingers {
    resting: bool,
}

impl RestingFingers {
    /// The step a scroll event of finger phase `fingers` makes, with
    /// `coasting` when its momentum phase is not `NSEventPhaseNone`.
    pub(crate) fn step(&mut self, fingers: FingerPhase, coasting: bool) -> HoldStep {
        let (hold, consumed) = match (fingers, self.resting) {
            (FingerPhase::MayBegin, _) if !coasting => {
                let begins = !self.resting;
                self.resting = true;
                (begins.then_some(TouchpadHoldPhase::Begin), true)
            }
            (FingerPhase::Cancelled, true) => {
                self.resting = false;
                (Some(TouchpadHoldPhase::End), true)
            }
            (FingerPhase::Began, true) => {
                self.resting = false;
                (Some(TouchpadHoldPhase::Cancelled), false)
            }
            _ => (None, false),
        };
        HoldStep { hold, consumed }
    }
}

#[cfg(test)]
mod tests {
    use super::{FingerPhase, HoldStep, RestingFingers};
    use flui_platform::input::pointer::TouchpadHoldPhase;

    const fn step(hold: Option<TouchpadHoldPhase>, consumed: bool) -> HoldStep {
        HoldStep { hold, consumed }
    }

    #[test]
    fn resting_fingers_begin_a_hold_that_a_lift_ends_and_a_scroll_cancels() {
        let mut fingers = RestingFingers::default();
        let rows = [
            // Two fingers touch: a hold begins, and is no scroll.
            (
                FingerPhase::MayBegin,
                false,
                step(Some(TouchpadHoldPhase::Begin), true),
            ),
            // AppKit repeats it: nothing new.
            (FingerPhase::MayBegin, false, step(None, true)),
            // They lift without moving: the hold ends.
            (
                FingerPhase::Cancelled,
                false,
                step(Some(TouchpadHoldPhase::End), true),
            ),
            // A cancel with no hold is the scroll grammar's to decline.
            (FingerPhase::Cancelled, false, step(None, false)),
            // They touch and move: the scroll cancels the hold and goes on.
            (
                FingerPhase::MayBegin,
                false,
                step(Some(TouchpadHoldPhase::Begin), true),
            ),
            (
                FingerPhase::Began,
                false,
                step(Some(TouchpadHoldPhase::Cancelled), false),
            ),
            (FingerPhase::Other, false, step(None, false)),
            // A may-begin while the platform coasts is momentum's.
            (FingerPhase::MayBegin, true, step(None, false)),
        ];
        for (index, (phase, coasting, expected)) in rows.into_iter().enumerate() {
            assert_eq!(fingers.step(phase, coasting), expected, "row {index}");
        }
    }
}
