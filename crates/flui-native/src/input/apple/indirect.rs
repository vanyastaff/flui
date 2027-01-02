//! An iPad's trackpad and mouse, as UIKit's gesture recognizers report
//! them. A recognizer reports a value cumulative since its gesture began
//! (a pan's translation, a pinch's scale, a rotation's angle) where the
//! assembly takes each event's change, so each gesture keeps the value it
//! last reported.

#![forbid(unsafe_code)]

use crate::input::assembly::GesturePhase;

/// Where a recognizer's gesture is, from its state: `None` for a state
/// that reports nothing (possible, failed).
pub(crate) fn phase(state: isize) -> Option<GesturePhase> {
    // UIGestureRecognizerState: possible, began, changed, ended,
    // cancelled, failed.
    match state {
        1 => Some(GesturePhase::Began),
        2 => Some(GesturePhase::Changed),
        3 => Some(GesturePhase::Ended),
        4 => Some(GesturePhase::Cancelled),
        _ => None,
    }
}

/// The last cumulative value of each indirect gesture.
#[derive(Debug, Default)]
pub(crate) struct IndirectGestures {
    translation: Option<(f64, f64)>,
    scale: Option<f64>,
    rotation: Option<f64>,
}

impl IndirectGestures {
    /// A pan's change in `phase` to `translation`; a non-finite
    /// translation moves nothing.
    pub(crate) fn translate(&mut self, phase: GesturePhase, translation: (f64, f64)) -> (f64, f64) {
        let last = self.translation.unwrap_or((0.0, 0.0));
        let finite = translation.0.is_finite() && translation.1.is_finite();
        let now = if finite { translation } else { last };
        self.translation = keep(phase, now);
        (now.0 - last.0, now.1 - last.1)
    }

    /// A pinch's change in `phase` to `scale`, as a ratio; a scale that
    /// is not positive and finite changes nothing.
    pub(crate) fn scale(&mut self, phase: GesturePhase, scale: f64) -> f64 {
        let last = self.scale.unwrap_or(1.0);
        let now = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            last
        };
        self.scale = keep(phase, now);
        now / last
    }

    /// A rotation's change in `phase` to `radians`, clockwise.
    pub(crate) fn rotate(&mut self, phase: GesturePhase, radians: f64) -> f64 {
        let last = self.rotation.unwrap_or(0.0);
        let now = if radians.is_finite() { radians } else { last };
        self.rotation = keep(phase, now);
        now - last
    }
}

/// The value a gesture keeps after `phase`: none once it is over.
fn keep<T>(phase: GesturePhase, value: T) -> Option<T> {
    matches!(phase, GesturePhase::Began | GesturePhase::Changed).then_some(value)
}

/// The button an indirect press is, from its event's `buttonMask`.
pub(crate) fn button(mask: isize) -> flui_platform::input::pointer::PointerButton {
    use flui_platform::input::pointer::PointerButton;
    // UIEventButtonMask: primary 1 << 0, secondary 1 << 1.
    if mask & 0b10 != 0 && mask & 0b01 == 0 {
        PointerButton::SECONDARY
    } else {
        PointerButton::PRIMARY
    }
}

/// Every button held in a UIKit `UIEventButtonMask`.
pub(crate) fn buttons(mask: isize) -> flui_platform::input::pointer::PointerButtons {
    use flui_platform::input::pointer::{PointerButton, PointerButtons};
    let mut held = PointerButtons::NONE;
    if mask & 0b01 != 0 {
        held = held.with(PointerButton::PRIMARY);
    }
    if mask & 0b10 != 0 {
        held = held.with(PointerButton::SECONDARY);
    }
    if mask & 0b100 != 0 {
        held = held.with(PointerButton::AUXILIARY);
    }
    held
}

/// Compute the exact buttons added and removed between `held` and `live`
/// in deterministic order so `ContactRegistry` receives matching `Press` and
/// `Release` transitions for chorded indirect mouse buttons.
pub(crate) fn diff_buttons(
    held: flui_platform::input::pointer::PointerButtons,
    live: flui_platform::input::pointer::PointerButtons,
) -> (
    smallvec::SmallVec<[flui_platform::input::pointer::PointerButton; 3]>,
    smallvec::SmallVec<[flui_platform::input::pointer::PointerButton; 3]>,
) {
    use flui_platform::input::pointer::PointerButton;
    let mut added = smallvec::SmallVec::new();
    let mut removed = smallvec::SmallVec::new();
    for button in [
        PointerButton::PRIMARY,
        PointerButton::SECONDARY,
        PointerButton::AUXILIARY,
    ] {
        let was = held.contains(button);
        let now = live.contains(button);
        if now && !was {
            added.push(button);
        } else if was && !now {
            removed.push(button);
        }
    }
    (added, removed)
}

/// Whether `point` is off a view of `size`, whose origin is its corner: the
/// cursor is over something else, or past the window's edge.
pub(crate) fn is_outside((x, y): (f64, f64), (width, height): (f64, f64)) -> bool {
    !(0.0..width).contains(&x) || !(0.0..height).contains(&y)
}

#[cfg(test)]
mod tests {
    use super::{IndirectGestures, button, is_outside, phase};
    use crate::input::assembly::GesturePhase::{Began, Cancelled, Changed, Ended};
    use flui_platform::input::pointer::PointerButton;

    #[test]
    fn cumulative_recognizer_values_become_changes() {
        let mut gestures = IndirectGestures::default();
        assert_eq!(gestures.translate(Began, (2.0, -1.0)), (2.0, -1.0));
        assert_eq!(gestures.translate(Changed, (5.0, -1.0)), (3.0, 0.0));
        assert_eq!(
            gestures.translate(Changed, (f64::NAN, 0.0)),
            (0.0, 0.0),
            "no reading"
        );
        assert_eq!(gestures.translate(Ended, (6.0, 1.0)), (1.0, 2.0));
        assert_eq!(
            gestures.translate(Began, (1.0, 1.0)),
            (1.0, 1.0),
            "the next pan starts from rest"
        );

        assert_eq!(gestures.scale(Began, 2.0), 2.0);
        assert_eq!(gestures.scale(Changed, 3.0), 1.5);
        assert_eq!(gestures.scale(Changed, 0.0), 1.0, "no reading");
        assert_eq!(gestures.scale(Cancelled, 1.5), 0.5);
        assert_eq!(gestures.scale(Began, 1.25), 1.25);

        assert_eq!(gestures.rotate(Began, 0.5), 0.5);
        assert_eq!(gestures.rotate(Changed, 0.25), -0.25);
        assert_eq!(gestures.rotate(Ended, 0.25), 0.0);
        assert_eq!(gestures.rotate(Began, 0.1), 0.1);
    }

    #[test]
    fn a_wheel_notch_reads_as_notched_points_and_a_trackpad_as_precise() {
        use flui_platform::input::pointer::{ScrollPrecision, ScrollUnit};
        let (notch, precision) =
            crate::input::apple::wheel::notched_points(0.0, 12.0).expect("a finite step");
        assert_eq!(precision, ScrollPrecision::Notched);
        assert_eq!(notch.unit(), ScrollUnit::Pixels);
        let (_, precision) =
            crate::input::apple::wheel::step(None, true, 0.0, 12.0).expect("a finite step");
        assert_eq!(precision, ScrollPrecision::Precise);
    }

    #[test]
    fn recognizer_states_and_buttons_read_as_uikit_documents_them() {
        let phases = [0, 1, 2, 3, 4, 5].map(phase);
        assert_eq!(
            phases,
            [
                None,
                Some(Began),
                Some(Changed),
                Some(Ended),
                Some(Cancelled),
                None
            ]
        );
        assert_eq!(button(0b01), PointerButton::PRIMARY);
        assert_eq!(button(0b10), PointerButton::SECONDARY);
        let chord = super::buttons(0b11);
        assert!(chord.contains(PointerButton::PRIMARY));
        assert!(chord.contains(PointerButton::SECONDARY));
        assert!(!chord.contains(PointerButton::AUXILIARY));

        // Chorded transition diff: primary down -> secondary added -> primary
        // released while secondary stays held -> secondary released.
        use flui_platform::input::pointer::PointerButtons;
        let (added, removed) = super::diff_buttons(PointerButtons::NONE, super::buttons(0b01));
        assert_eq!(added.as_slice(), &[PointerButton::PRIMARY]);
        assert!(removed.is_empty());
        let (added, removed) = super::diff_buttons(super::buttons(0b01), super::buttons(0b11));
        assert_eq!(added.as_slice(), &[PointerButton::SECONDARY]);
        assert!(removed.is_empty());
        let (added, removed) = super::diff_buttons(super::buttons(0b11), super::buttons(0b10));
        assert!(added.is_empty());
        assert_eq!(removed.as_slice(), &[PointerButton::PRIMARY]);
        let (added, removed) = super::diff_buttons(super::buttons(0b10), PointerButtons::NONE);
        assert!(added.is_empty());
        assert_eq!(removed.as_slice(), &[PointerButton::SECONDARY]);
        assert_eq!(
            button(0b11),
            PointerButton::PRIMARY,
            "the first press leads"
        );
        assert_eq!(button(0), PointerButton::PRIMARY, "no mask: a tap");
    }

    /// The far edges are the first points past the view.
    #[test]
    fn a_point_past_an_edge_is_outside() {
        let size = (100.0, 50.0);
        for (point, outside) in [
            ((0.0, 0.0), false),
            ((99.5, 49.5), false),
            ((100.0, 10.0), true),
            ((10.0, 50.0), true),
            ((-0.5, 10.0), true),
            ((10.0, -0.5), true),
        ] {
            assert_eq!(is_outside(point, size), outside, "{point:?}");
        }
    }
}
