//! A click with Control held, which on a Mac is a secondary one
//! ([`ControlClick`]).
//!
//! AppKit, Chrome and Safari report the button that went down, the primary
//! one, and leave the meaning to the application: AppKit's own views ask for
//! their menu (`menuForEvent:`) on such a press. Firefox names the secondary
//! button at the press, but reports the primary one as held, and names either
//! at the release, by whether Control is still down (`nsCocoaWindow.mm`,
//! `dom.event.treat_ctrl_click_as_right_click.disabled` off). A page hears one
//! press of the secondary button in each case, from the press to the release,
//! so a menu opens for the users of a one-button mouse as for those of two.

#![forbid(unsafe_code)]

use flui_platform::input::keyboard::Modifiers;
use flui_platform::input::pointer::{PointerButton, PointerKind};

use crate::input::assembly::{NativeContact, NativeReading, NativeSurface, ReadingAction};

/// The mouse's click with Control held, where there is one: Control may be let
/// go before the button is.
///
/// A pen's tip is its contact, which no other button starts, and a finger has
/// one meaning: both are read as they are.
#[derive(Debug, Default)]
pub struct ControlClick {
    /// The contact and the surface it went down on.
    click: Option<(NativeContact, NativeSurface)>,
    /// The mouse's own secondary button, which holds the page's as the click does.
    secondary_is_down: bool,
}

impl ControlClick {
    /// `reading` as the page hears it. A pointer `locked` in place opens no
    /// menu, so a press of it stays the primary one, but where Firefox names it
    /// the secondary one itself. A mouse event goes through here on
    /// its way to [`decode`](crate::input::assembly::decode).
    #[must_use]
    pub fn read(&mut self, mut reading: NativeReading, locked: bool) -> NativeReading {
        use ReadingAction::{Cancel, Move, Press, Release};
        const PRIMARY: PointerButton = PointerButton::PRIMARY;
        const SECONDARY: PointerButton = PointerButton::SECONDARY;

        if reading.kind != PointerKind::Mouse {
            return reading;
        }
        let mine = (reading.contact, reading.surface);
        let holds = |button| reading.buttons.map(|held| held.contains(button));
        let (primary, secondary) = (holds(PRIMARY), holds(SECONDARY));
        match reading.action {
            Cancel(_) => *self = Self::default(),
            Press(SECONDARY) if primary == Some(true) && secondary == Some(false) => {
                self.click = Some(mine);
            }
            Press(SECONDARY) => self.secondary_is_down = true,
            Release(SECONDARY) => self.secondary_is_down = false,
            _ => {}
        }
        if let Some(is_down) = secondary {
            self.secondary_is_down = is_down;
        }
        match reading.action {
            Press(PRIMARY) => {
                let clicks = !locked
                    && !self.secondary_is_down
                    && reading.modifiers.contains(Modifiers::CONTROL);
                self.click = clicks.then_some(mine);
            }
            // The release never came.
            Press(_) | Move if primary == Some(false) => self.click = None,
            _ => {}
        }
        if !self.is_of(reading.contact) {
            return reading;
        }
        match reading.action {
            Press(PRIMARY) => reading.action = Press(SECONDARY),
            Release(button)
                if button == PRIMARY || (button == SECONDARY && primary == Some(false)) =>
            {
                self.click = None;
                // The page's button is up once both that hold it are.
                reading.action = if self.secondary_is_down {
                    Move
                } else {
                    Release(SECONDARY)
                };
            }
            Release(SECONDARY) => reading.action = Move,
            _ => {}
        }
        if let Some(held) = &mut reading.buttons
            && held.contains(PRIMARY)
        {
            *held = held.without(PRIMARY).with(SECONDARY);
        }
        reading
    }

    /// The button the page hears `button` of `contact` as, while it is held.
    #[must_use]
    pub fn heard(&self, contact: NativeContact, button: PointerButton) -> PointerButton {
        if self.is_of(contact) && button == PointerButton::PRIMARY {
            PointerButton::SECONDARY
        } else {
            button
        }
    }

    /// `surface` went away, and a click that began on it with no reading of the release.
    pub fn forget(&mut self, surface: NativeSurface) {
        if self.click.is_some_and(|(_, began)| began == surface) {
            *self = Self::default();
        }
    }

    fn is_of(&self, contact: NativeContact) -> bool {
        self.click.is_some_and(|(clicking, _)| clicking == contact)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::assembly::{NativeCancel, ReadingTime};
    use flui_platform::EventTime;
    use flui_platform::input::pointer::{PenTool, PointerButtons};

    const LEFT: PointerButton = PointerButton::PRIMARY;
    const RIGHT: PointerButton = PointerButton::SECONDARY;
    const NONE: PointerButtons = PointerButtons::NONE;
    const LEFT_HELD: PointerButtons = PointerButtons::only(LEFT);
    const RIGHT_HELD: PointerButtons = PointerButtons::only(RIGHT);
    use ReadingAction::{Move, Press, Release};

    fn reading(kind: PointerKind, action: ReadingAction, modifiers: Modifiers) -> NativeReading {
        let time = ReadingTime::epoch(EventTime::from_nanos(1));
        NativeReading::new(NativeContact(0), kind, action, time).with_modifiers(modifiers)
    }

    /// What a page hears of each step of the mouse in turn: the action, whether Control is
    /// held, and the buttons the platform says are down after it, where it says.
    fn heard(
        steps: &[(ReadingAction, bool, Option<PointerButtons>)],
    ) -> Vec<(ReadingAction, Option<PointerButtons>)> {
        let mut click = ControlClick::default();
        let read = |&(action, control, held): &(_, bool, Option<_>)| {
            let modifiers = if control {
                Modifiers::CONTROL
            } else {
                Modifiers::NONE
            };
            let mut given = reading(PointerKind::Mouse, action, modifiers);
            given.buttons = held;
            let read = click.read(given, false);
            (read.action, read.buttons)
        };
        steps.iter().map(read).collect()
    }

    /// From the press to the release, whenever Control is let go; the next press
    /// is read by the keys held then.
    ///
    /// Red-check:
    /// ```diff
    /// src/input/control_click.rs
    /// -                self.click = clicks.then_some(mine);
    /// +                self.click = None.filter(|_| clicks);
    /// ```
    #[test]
    fn a_control_click_is_a_secondary_press_to_its_release() {
        let cancelled = ReadingAction::Cancel(NativeCancel::Platform);
        let steps = [
            (Press(LEFT), true, Some(LEFT_HELD)),
            (Move, false, Some(LEFT_HELD)),
            (Release(LEFT), false, Some(NONE)),
            (Press(LEFT), false, Some(LEFT_HELD)),
            // Control comes too late to change what the press was.
            (Release(LEFT), true, Some(NONE)),
            (Press(LEFT), true, Some(LEFT_HELD)),
            (cancelled, false, Some(NONE)),
            (Move, false, Some(LEFT_HELD)),
        ];
        let expected = [
            (Press(RIGHT), Some(RIGHT_HELD)),
            (Move, Some(RIGHT_HELD)),
            (Release(RIGHT), Some(NONE)),
            (Press(LEFT), Some(LEFT_HELD)),
            (Release(LEFT), Some(NONE)),
            (Press(RIGHT), Some(RIGHT_HELD)),
            (cancelled, Some(NONE)),
            (Move, Some(LEFT_HELD)),
        ];
        assert_eq!(heard(&steps), expected);
    }

    /// The real secondary button beside the click: the page's goes up with the
    /// last of the two, whether or not the platform says what is held. With
    /// that button already down a primary press is no click.
    #[test]
    fn the_secondary_button_is_up_once_both_that_hold_it_are() {
        let both = LEFT_HELD.with(RIGHT);
        for told in [true, false] {
            let held = |buttons| told.then_some(buttons);
            let actions = |steps: &[_]| -> Vec<_> {
                heard(steps).into_iter().map(|(action, _)| action).collect()
            };
            assert_eq!(
                actions(&[
                    (Press(LEFT), true, held(LEFT_HELD)),
                    (Press(RIGHT), true, held(both)),
                    (Release(RIGHT), true, held(LEFT_HELD)),
                    (Release(LEFT), true, held(NONE)),
                ]),
                [Press(RIGHT), Press(RIGHT), Move, Release(RIGHT)]
            );
            assert_eq!(
                actions(&[
                    (Press(LEFT), true, held(LEFT_HELD)),
                    (Press(RIGHT), true, held(both)),
                    (Release(LEFT), true, held(RIGHT_HELD)),
                    (Release(RIGHT), true, held(NONE)),
                ]),
                [Press(RIGHT), Press(RIGHT), Move, Release(RIGHT)]
            );
            assert_eq!(
                actions(&[
                    (Press(RIGHT), true, held(RIGHT_HELD)),
                    (Press(LEFT), true, held(both)),
                    (Release(LEFT), true, held(RIGHT_HELD)),
                    (Release(RIGHT), true, held(NONE)),
                ]),
                [Press(RIGHT), Press(LEFT), Release(LEFT), Release(RIGHT)]
            );
        }
    }

    /// Firefox names the secondary button and says the primary one is held; its
    /// release names either.
    #[test]
    fn a_click_firefox_names_secondary_holds_it_to_the_release() {
        for (released, control) in [(RIGHT, true), (LEFT, false)] {
            assert_eq!(
                heard(&[
                    (Press(RIGHT), true, Some(LEFT_HELD)),
                    (Move, control, Some(LEFT_HELD)),
                    (Release(released), control, Some(NONE)),
                ]),
                [
                    (Press(RIGHT), Some(RIGHT_HELD)),
                    (Move, Some(RIGHT_HELD)),
                    (Release(RIGHT), Some(NONE)),
                ]
            );
        }
    }

    /// The release was lost with the window's focus: a reading that says the
    /// button is up ends the click, and so does [`ControlClick::forget`].
    #[test]
    fn a_click_whose_release_was_lost_is_over() {
        let mut click = ControlClick::default();
        let press = reading(PointerKind::Mouse, Press(LEFT), Modifiers::CONTROL);
        let moved = reading(PointerKind::Mouse, Move, Modifiers::NONE).with_buttons(NONE);
        let _pressed = click.read(press, false);
        assert_eq!(click.heard(press.contact, LEFT), RIGHT);
        let _moved = click.read(moved, false);
        assert_eq!(click.heard(press.contact, LEFT), LEFT);

        let _pressed = click.read(press, false);
        // A menu closes under the click.
        click.forget(NativeSurface(9));
        assert_eq!(click.heard(press.contact, LEFT), RIGHT);
        click.forget(press.surface);
        assert_eq!(click.heard(press.contact, LEFT), LEFT);
    }

    /// The lock may begin while a click is held, whose release is still its own.
    #[test]
    fn a_press_of_a_locked_pointer_is_the_button_that_went_down() {
        let mut click = ControlClick::default();
        let press = reading(PointerKind::Mouse, Press(LEFT), Modifiers::CONTROL);
        assert_eq!(click.read(press, true), press);
        assert_eq!(click.heard(press.contact, LEFT), LEFT);
        let _clicked = click.read(press, false);
        let released = reading(PointerKind::Mouse, Release(LEFT), Modifiers::NONE);
        assert_eq!(click.read(released, true).action, Release(RIGHT));
    }

    /// A finger and a pen's tip are read as they are and leave the mouse's click
    /// alone, and the other buttons keep what they are.
    #[test]
    fn a_touch_a_pen_and_the_other_buttons_are_read_as_they_are() {
        let mut click = ControlClick::default();
        let _clicked = click.read(
            reading(PointerKind::Mouse, Press(LEFT), Modifiers::CONTROL),
            false,
        );
        let pen = PointerKind::Pen { tool: PenTool::Tip };
        for (kind, button) in [
            (PointerKind::Touch, LEFT),
            (pen, LEFT),
            (PointerKind::Mouse, PointerButton::AUXILIARY),
        ] {
            let given = reading(kind, Press(button), Modifiers::CONTROL);
            assert_eq!(click.read(given, false), given);
            assert_eq!(click.heard(NativeContact(0), LEFT), RIGHT);
        }
    }
}
