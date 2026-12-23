//! What a hardware keyboard's press means on iOS and iPadOS: its key from the
//! usage `UIKey` gives, and its modifiers from `UIKeyModifierFlags`.
//!
//! Kept host-independent so unit tests run on every CI platform.

#![forbid(unsafe_code)]

use flui_platform::EventTime;
use flui_platform::input::keyboard::{
    Code, Key, KeyEvent, KeyPress, KeyState, Modifiers, NamedKey,
};

use crate::input::apple::keys::{named_key, typed_text};
use crate::input::physical_keys::code_of_hid_usage;

/// Which `UIResponder` press callback delivered a hardware key press.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PressPhase {
    /// `pressesBegan:withEvent:`.
    Began,
    /// `pressesEnded:withEvent:`.
    Ended,
    /// `pressesCancelled:withEvent:`.
    Cancelled,
}

/// `UIKeyModifierFlags` raw bit values (`UICommand.h`).
pub(crate) mod flags {
    pub const SHIFT: isize = 1 << 17;
    pub const CONTROL: isize = 1 << 18;
    pub const ALTERNATE: isize = 1 << 19;
    pub const COMMAND: isize = 1 << 20;
}

/// Decode `UIKeyModifierFlags` bitmask into W3C [`Modifiers`].
#[must_use]
pub(crate) const fn modifier_flags_to_modifiers(bits: isize) -> Modifiers {
    let mut modifiers = Modifiers::NONE;
    if (bits & flags::SHIFT) != 0 {
        modifiers = modifiers.union(Modifiers::SHIFT);
    }
    if (bits & flags::CONTROL) != 0 {
        modifiers = modifiers.union(Modifiers::CONTROL);
    }
    if (bits & flags::ALTERNATE) != 0 {
        modifiers = modifiers.union(Modifiers::ALT);
    }
    if (bits & flags::COMMAND) != 0 {
        modifiers = modifiers.union(Modifiers::META);
    }
    modifiers
}

/// The logical [`Key`] of the key at `code`, from a `UIKey`'s character strings.
#[must_use]
pub(crate) fn extract_key(
    code: Code,
    characters: &str,
    ignoring_modifiers: &str,
    control: bool,
) -> Key {
    if let Some(named) = named_key(code) {
        return named;
    }
    let text = typed_text(characters, ignoring_modifiers, control);
    if text.is_empty() {
        Key::Named(NamedKey::Unidentified)
    } else {
        Key::character(text)
    }
}

/// Translate one hardware key press reading into a [`KeyEvent`].
#[must_use]
pub(crate) fn translate_press(
    phase: PressPhase,
    usage: isize,
    characters: &str,
    ignoring_modifiers: &str,
    modifier_bits: isize,
    time: EventTime,
    pressed_as: &mut crate::input::keys::PressedAs<isize>,
) -> KeyEvent {
    let code = code_of_hid_usage(usage);
    let modifiers = modifier_flags_to_modifiers(modifier_bits);
    let key = extract_key(
        code,
        characters,
        ignoring_modifiers,
        modifiers.contains(Modifiers::CONTROL),
    );
    let state = match phase {
        PressPhase::Began => KeyState::Down(KeyPress::First),
        PressPhase::Ended | PressPhase::Cancelled => KeyState::Up,
    };
    let event = KeyEvent::new(state, key, code, time)
        .with_location(crate::input::keys::location_for_code(code))
        .with_modifiers(modifiers);
    pressed_as.settle(Some(usage), event)
}

#[cfg(test)]
mod tests {
    use flui_platform::input::keyboard::Location;

    use super::*;

    /// USB HID usages of the keyboard page.
    mod usage {
        pub(super) const C: isize = 0x06;
        pub(super) const UP_ARROW: isize = 0x52;
        pub(super) const LANG1: isize = 0x90;
        pub(super) const RIGHT_COMMAND: isize = 0xE7;
    }

    #[test]
    fn ui_key_modifier_flags_decode_all_four_modifiers() {
        assert_eq!(modifier_flags_to_modifiers(0), Modifiers::NONE);
        assert_eq!(
            modifier_flags_to_modifiers(
                flags::SHIFT | flags::CONTROL | flags::ALTERNATE | flags::COMMAND
            ),
            Modifiers::SHIFT | Modifiers::CONTROL | Modifiers::ALT | Modifiers::META
        );
    }

    #[test]
    fn translate_press_handles_ctrl_chords_cancelled_releases_and_modifiers() {
        let mut pressed_as = crate::input::keys::PressedAs::default();
        let t = EventTime::from_nanos(1_000);

        // Ctrl+C yields "c" instead of C0 "\u{3}".
        let down = translate_press(
            PressPhase::Began,
            usage::C,
            "\u{3}",
            "c",
            flags::CONTROL,
            t,
            &mut pressed_as,
        );
        assert_eq!(down.state, KeyState::Down(KeyPress::First));
        assert_eq!(down.code, Code::KeyC);
        assert_eq!(down.key, Key::character("c"));
        assert_eq!(down.modifiers, Modifiers::CONTROL);

        // Cancelled press maps to KeyState::Up so keys never stick.
        let cancelled = translate_press(
            PressPhase::Cancelled,
            usage::C,
            "\u{3}",
            "c",
            flags::CONTROL,
            t,
            &mut pressed_as,
        );
        assert_eq!(cancelled.state, KeyState::Up);
        assert_eq!(cancelled.key, Key::character("c"));

        // Right Command reports Location::Right and NamedKey::Meta.
        let cmd = translate_press(
            PressPhase::Began,
            usage::RIGHT_COMMAND,
            "",
            "",
            flags::COMMAND,
            t,
            &mut pressed_as,
        );
        assert_eq!(cmd.code, Code::MetaRight);
        assert_eq!(cmd.key, Key::Named(NamedKey::Meta));
        assert_eq!(cmd.location, Location::Right);

        let cmd_up = translate_press(
            PressPhase::Ended,
            usage::RIGHT_COMMAND,
            "",
            "",
            0,
            t,
            &mut pressed_as,
        );
        assert_eq!(cmd_up.state, KeyState::Up);
        assert_eq!(cmd_up.code, Code::MetaRight);
        assert_eq!(cmd_up.modifiers, Modifiers::NONE);
    }

    /// A key that types no text is named by its usage, whatever sentinel UIKit
    /// puts in its characters.
    #[test]
    fn a_press_that_types_no_text_is_named_by_its_usage() {
        for (usage, characters, code, named) in [
            (
                usage::UP_ARROW,
                "UIKeyInputUpArrow",
                Code::ArrowUp,
                NamedKey::ArrowUp,
            ),
            (usage::LANG1, "", Code::Lang1, NamedKey::KanaMode),
        ] {
            let press = translate_press(
                PressPhase::Began,
                usage,
                characters,
                characters,
                0,
                EventTime::from_nanos(1),
                &mut crate::input::keys::PressedAs::default(),
            );
            assert_eq!(press.code, code);
            assert_eq!(press.key, Key::Named(named), "{code:?}");
        }
    }
}
