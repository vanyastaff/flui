//! A primary press with Control held, which on a Mac is a secondary click
//! ([`ControlClick`]).
//!
//! AppKit and the browsers on macOS report the button that went down, the
//! primary one, and leave the meaning to the application: AppKit's own views
//! ask for their menu (`menuForEvent:`) on such a press. A page hears one press
//! of the secondary button in its place, from the press to the release, so a
//! menu opens for the users of a one-button mouse as for those of two.

#![forbid(unsafe_code)]

use flui_platform::input::keyboard::Modifiers;
use flui_platform::input::pointer::{PointerButton, PointerKind};

use crate::input::assembly::{NativeContact, NativeReading, ReadingAction};

/// The primary press held as a secondary one, where there is one: Control may be
/// let go before the button is.
#[derive(Debug, Default)]
pub struct ControlClick(Option<NativeContact>);

impl ControlClick {
    /// `reading` as the page hears it; a pointer `locked` in place opens no menu, so a press
    /// of it stays the primary one. Every reading of the pointer goes
    /// through here on its way to [`decode`](crate::input::assembly::decode).
    #[must_use]
    pub fn read(&mut self, mut reading: NativeReading, locked: bool) -> NativeReading {
        let (primary, secondary) = (PointerButton::PRIMARY, PointerButton::SECONDARY);
        if reading.action == ReadingAction::Press(primary) {
            let clicks = !locked
                && matches!(reading.kind, PointerKind::Mouse | PointerKind::Pen { .. })
                && reading.modifiers.contains(Modifiers::CONTROL);
            self.0 = clicks.then_some(reading.contact);
        }
        if self.0 != Some(reading.contact) {
            return reading;
        }
        match &mut reading.action {
            ReadingAction::Press(button) if *button == primary => *button = secondary,
            ReadingAction::Release(button) if *button == primary => {
                *button = secondary;
                self.0 = None;
            }
            ReadingAction::Cancel(_) => self.0 = None,
            _ => {}
        }
        if let Some(held) = &mut reading.buttons
            && held.contains(primary)
        {
            *held = held.without(primary).with(secondary);
        }
        reading
    }

    /// The button the page hears `button` of `contact` as, while it is held.
    #[must_use]
    pub fn heard(&self, contact: NativeContact, button: PointerButton) -> PointerButton {
        if self.0 == Some(contact) && button == PointerButton::PRIMARY {
            PointerButton::SECONDARY
        } else {
            button
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::assembly::{NativeCancel, ReadingTime};
    use flui_platform::EventTime;
    use flui_platform::input::pointer::PointerButtons;

    const PRESS: ReadingAction = ReadingAction::Press(PointerButton::PRIMARY);
    const RELEASE: ReadingAction = ReadingAction::Release(PointerButton::PRIMARY);
    const HELD: PointerButtons = PointerButtons::only(PointerButton::PRIMARY);
    const HELD_SECOND: PointerButtons = PointerButtons::only(PointerButton::SECONDARY);

    fn reading(kind: PointerKind, action: ReadingAction, modifiers: Modifiers) -> NativeReading {
        let time = ReadingTime::epoch(EventTime::from_nanos(1));
        NativeReading::new(NativeContact(0), kind, action, time).with_modifiers(modifiers)
    }

    /// From the press to the release, whenever Control is let go; the next press
    /// is read by the keys held then.
    ///
    /// Red-check:
    /// ```diff
    /// src/input/control_click.rs
    /// -            self.0 = clicks.then_some(reading.contact);
    /// +            self.0 = clicks.then_some(reading.contact).filter(|_| false);
    /// ```
    #[test]
    fn a_control_click_is_a_secondary_press_to_its_release() {
        let mut click = ControlClick::default();
        let mut read = |action, modifiers, held| {
            let read = click.read(
                reading(PointerKind::Mouse, action, modifiers).with_buttons(held),
                false,
            );
            (read.action, read.buttons.expect("the set was reported"))
        };
        let (control, none) = (Modifiers::CONTROL, Modifiers::NONE);
        let second = PointerButton::SECONDARY;
        let nothing = PointerButtons::NONE;
        let (moved, cancelled) = (
            ReadingAction::Move,
            ReadingAction::Cancel(NativeCancel::Platform),
        );
        for (action, modifiers, held, expected) in [
            (
                PRESS,
                control,
                HELD,
                (ReadingAction::Press(second), HELD_SECOND),
            ),
            (moved, none, HELD, (moved, HELD_SECOND)),
            (
                RELEASE,
                none,
                nothing,
                (ReadingAction::Release(second), nothing),
            ),
            (PRESS, none, HELD, (PRESS, HELD)),
            // Control comes too late to change what the press was.
            (RELEASE, control, nothing, (RELEASE, nothing)),
            (
                PRESS,
                control,
                HELD,
                (ReadingAction::Press(second), HELD_SECOND),
            ),
            (cancelled, none, nothing, (cancelled, nothing)),
            (moved, none, HELD, (moved, HELD)),
        ] {
            assert_eq!(read(action, modifiers, held), expected, "{action:?}");
        }
    }

    /// The lock may begin while a click is held, whose release is still its own.
    #[test]
    fn a_press_of_a_locked_pointer_is_the_button_that_went_down() {
        let mut click = ControlClick::default();
        let press = reading(PointerKind::Mouse, PRESS, Modifiers::CONTROL);
        assert_eq!(click.read(press, true), press);
        assert_eq!(
            click.heard(press.contact, PointerButton::PRIMARY),
            PointerButton::PRIMARY
        );
        let _clicked = click.read(press, false);
        assert_eq!(
            click.heard(press.contact, PointerButton::PRIMARY),
            PointerButton::SECONDARY
        );
        let released = click.read(reading(PointerKind::Mouse, RELEASE, Modifiers::NONE), true);
        assert_eq!(
            released.action,
            ReadingAction::Release(PointerButton::SECONDARY)
        );
    }

    /// A finger has no second button to stand for, and the other buttons keep
    /// what they are.
    #[test]
    fn a_touch_and_the_other_buttons_are_read_as_they_are() {
        let middle = ReadingAction::Press(PointerButton::AUXILIARY);
        for (kind, action) in [(PointerKind::Touch, PRESS), (PointerKind::Mouse, middle)] {
            let given = reading(kind, action, Modifiers::CONTROL);
            assert_eq!(ControlClick::default().read(given, false), given);
        }
    }
}
