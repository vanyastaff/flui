//! Pure USB HID Usage Page 0x07 (`UIKeyboardHIDUsage`) and
//! `UIKeyModifierFlags` translation for iOS/iPadOS hardware keyboards.
//!
//! Kept host-independent so unit tests run on every CI platform.

#![forbid(unsafe_code)]

use flui_platform::EventTime;
use flui_platform::input::keyboard::{
    Code, Key, KeyEvent, KeyPress, KeyState, Modifiers, NamedKey,
};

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

/// USB HID Usage Page 0x07 constants matching `UIKeyboardHIDUsage`.
pub(crate) mod hid {
    pub const KEYBOARD_A: isize = 0x04;
    pub const KEYBOARD_B: isize = 0x05;
    pub const KEYBOARD_C: isize = 0x06;
    pub const KEYBOARD_D: isize = 0x07;
    pub const KEYBOARD_E: isize = 0x08;
    pub const KEYBOARD_F: isize = 0x09;
    pub const KEYBOARD_G: isize = 0x0A;
    pub const KEYBOARD_H: isize = 0x0B;
    pub const KEYBOARD_I: isize = 0x0C;
    pub const KEYBOARD_J: isize = 0x0D;
    pub const KEYBOARD_K: isize = 0x0E;
    pub const KEYBOARD_L: isize = 0x0F;
    pub const KEYBOARD_M: isize = 0x10;
    pub const KEYBOARD_N: isize = 0x11;
    pub const KEYBOARD_O: isize = 0x12;
    pub const KEYBOARD_P: isize = 0x13;
    pub const KEYBOARD_Q: isize = 0x14;
    pub const KEYBOARD_R: isize = 0x15;
    pub const KEYBOARD_S: isize = 0x16;
    pub const KEYBOARD_T: isize = 0x17;
    pub const KEYBOARD_U: isize = 0x18;
    pub const KEYBOARD_V: isize = 0x19;
    pub const KEYBOARD_W: isize = 0x1A;
    pub const KEYBOARD_X: isize = 0x1B;
    pub const KEYBOARD_Y: isize = 0x1C;
    pub const KEYBOARD_Z: isize = 0x1D;

    pub const KEYBOARD_1: isize = 0x1E;
    pub const KEYBOARD_2: isize = 0x1F;
    pub const KEYBOARD_3: isize = 0x20;
    pub const KEYBOARD_4: isize = 0x21;
    pub const KEYBOARD_5: isize = 0x22;
    pub const KEYBOARD_6: isize = 0x23;
    pub const KEYBOARD_7: isize = 0x24;
    pub const KEYBOARD_8: isize = 0x25;
    pub const KEYBOARD_9: isize = 0x26;
    pub const KEYBOARD_0: isize = 0x27;

    pub const RETURN_OR_ENTER: isize = 0x28;
    pub const ESCAPE: isize = 0x29;
    pub const DELETE_OR_BACKSPACE: isize = 0x2A;
    pub const TAB: isize = 0x2B;
    pub const SPACEBAR: isize = 0x2C;
    pub const HYPHEN: isize = 0x2D;
    pub const EQUAL_SIGN: isize = 0x2E;
    pub const OPEN_BRACKET: isize = 0x2F;
    pub const CLOSE_BRACKET: isize = 0x30;
    pub const BACKSLASH: isize = 0x31;
    pub const NON_US_POUND: isize = 0x32;
    pub const SEMICOLON: isize = 0x33;
    pub const QUOTE: isize = 0x34;
    pub const GRAVE_ACCENT_AND_TILDE: isize = 0x35;
    pub const COMMA: isize = 0x36;
    pub const PERIOD: isize = 0x37;
    pub const SLASH: isize = 0x38;
    pub const CAPS_LOCK: isize = 0x39;

    pub const F1: isize = 0x3A;
    pub const F2: isize = 0x3B;
    pub const F3: isize = 0x3C;
    pub const F4: isize = 0x3D;
    pub const F5: isize = 0x3E;
    pub const F6: isize = 0x3F;
    pub const F7: isize = 0x40;
    pub const F8: isize = 0x41;
    pub const F9: isize = 0x42;
    pub const F10: isize = 0x43;
    pub const F11: isize = 0x44;
    pub const F12: isize = 0x45;

    pub const PRINT_SCREEN: isize = 0x46;
    pub const SCROLL_LOCK: isize = 0x47;
    pub const PAUSE: isize = 0x48;
    pub const INSERT: isize = 0x49;
    pub const HOME: isize = 0x4A;
    pub const PAGE_UP: isize = 0x4B;
    pub const DELETE_FORWARD: isize = 0x4C;
    pub const END: isize = 0x4D;
    pub const PAGE_DOWN: isize = 0x4E;
    pub const RIGHT_ARROW: isize = 0x4F;
    pub const LEFT_ARROW: isize = 0x50;
    pub const DOWN_ARROW: isize = 0x51;
    pub const UP_ARROW: isize = 0x52;

    pub const KEYPAD_NUM_LOCK: isize = 0x53;
    pub const KEYPAD_SLASH: isize = 0x54;
    pub const KEYPAD_ASTERISK: isize = 0x55;
    pub const KEYPAD_HYPHEN: isize = 0x56;
    pub const KEYPAD_PLUS: isize = 0x57;
    pub const KEYPAD_ENTER: isize = 0x58;
    pub const KEYPAD_1: isize = 0x59;
    pub const KEYPAD_2: isize = 0x5A;
    pub const KEYPAD_3: isize = 0x5B;
    pub const KEYPAD_4: isize = 0x5C;
    pub const KEYPAD_5: isize = 0x5D;
    pub const KEYPAD_6: isize = 0x5E;
    pub const KEYPAD_7: isize = 0x5F;
    pub const KEYPAD_8: isize = 0x60;
    pub const KEYPAD_9: isize = 0x61;
    pub const KEYPAD_0: isize = 0x62;
    pub const KEYPAD_PERIOD: isize = 0x63;
    pub const NON_US_BACKSLASH: isize = 0x64;
    pub const APPLICATION: isize = 0x65;
    pub const KEYPAD_EQUAL_SIGN: isize = 0x67;

    pub const F13: isize = 0x68;
    pub const F14: isize = 0x69;
    pub const F15: isize = 0x6A;
    pub const F16: isize = 0x6B;
    pub const F17: isize = 0x6C;
    pub const F18: isize = 0x6D;
    pub const F19: isize = 0x6E;
    pub const F20: isize = 0x6F;
    pub const F21: isize = 0x70;
    pub const F22: isize = 0x71;
    pub const F23: isize = 0x72;
    pub const F24: isize = 0x73;

    pub const MUTE: isize = 0x7F;
    pub const VOLUME_UP: isize = 0x80;
    pub const VOLUME_DOWN: isize = 0x81;
    pub const KEYPAD_COMMA: isize = 0x85;
    pub const INTERNATIONAL1: isize = 0x87;
    pub const INTERNATIONAL3: isize = 0x89;
    pub const LANG1: isize = 0x90;
    pub const LANG2: isize = 0x91;

    pub const LEFT_CONTROL: isize = 0xE0;
    pub const LEFT_SHIFT: isize = 0xE1;
    pub const LEFT_ALT: isize = 0xE2;
    pub const LEFT_GUI: isize = 0xE3;
    pub const RIGHT_CONTROL: isize = 0xE4;
    pub const RIGHT_SHIFT: isize = 0xE5;
    pub const RIGHT_ALT: isize = 0xE6;
    pub const RIGHT_GUI: isize = 0xE7;
}

/// `UIKeyModifierFlags` raw bit values (`UICommand.h`).
pub(crate) mod flags {
    pub const SHIFT: isize = 1 << 17;
    pub const CONTROL: isize = 1 << 18;
    pub const ALTERNATE: isize = 1 << 19;
    pub const COMMAND: isize = 1 << 20;
}

/// Map a USB HID Usage Page 0x07 code (`UIKeyboardHIDUsage.0`) to a W3C [`Code`].
#[must_use]
pub(crate) const fn hid_usage_to_code(usage: isize) -> Code {
    match usage {
        hid::KEYBOARD_A => Code::KeyA,
        hid::KEYBOARD_B => Code::KeyB,
        hid::KEYBOARD_C => Code::KeyC,
        hid::KEYBOARD_D => Code::KeyD,
        hid::KEYBOARD_E => Code::KeyE,
        hid::KEYBOARD_F => Code::KeyF,
        hid::KEYBOARD_G => Code::KeyG,
        hid::KEYBOARD_H => Code::KeyH,
        hid::KEYBOARD_I => Code::KeyI,
        hid::KEYBOARD_J => Code::KeyJ,
        hid::KEYBOARD_K => Code::KeyK,
        hid::KEYBOARD_L => Code::KeyL,
        hid::KEYBOARD_M => Code::KeyM,
        hid::KEYBOARD_N => Code::KeyN,
        hid::KEYBOARD_O => Code::KeyO,
        hid::KEYBOARD_P => Code::KeyP,
        hid::KEYBOARD_Q => Code::KeyQ,
        hid::KEYBOARD_R => Code::KeyR,
        hid::KEYBOARD_S => Code::KeyS,
        hid::KEYBOARD_T => Code::KeyT,
        hid::KEYBOARD_U => Code::KeyU,
        hid::KEYBOARD_V => Code::KeyV,
        hid::KEYBOARD_W => Code::KeyW,
        hid::KEYBOARD_X => Code::KeyX,
        hid::KEYBOARD_Y => Code::KeyY,
        hid::KEYBOARD_Z => Code::KeyZ,

        hid::KEYBOARD_1 => Code::Digit1,
        hid::KEYBOARD_2 => Code::Digit2,
        hid::KEYBOARD_3 => Code::Digit3,
        hid::KEYBOARD_4 => Code::Digit4,
        hid::KEYBOARD_5 => Code::Digit5,
        hid::KEYBOARD_6 => Code::Digit6,
        hid::KEYBOARD_7 => Code::Digit7,
        hid::KEYBOARD_8 => Code::Digit8,
        hid::KEYBOARD_9 => Code::Digit9,
        hid::KEYBOARD_0 => Code::Digit0,

        hid::RETURN_OR_ENTER => Code::Enter,
        hid::ESCAPE => Code::Escape,
        hid::DELETE_OR_BACKSPACE => Code::Backspace,
        hid::TAB => Code::Tab,
        hid::SPACEBAR => Code::Space,
        hid::HYPHEN => Code::Minus,
        hid::EQUAL_SIGN => Code::Equal,
        hid::OPEN_BRACKET => Code::BracketLeft,
        hid::CLOSE_BRACKET => Code::BracketRight,
        hid::BACKSLASH | hid::NON_US_POUND => Code::Backslash,
        hid::SEMICOLON => Code::Semicolon,
        hid::QUOTE => Code::Quote,
        hid::GRAVE_ACCENT_AND_TILDE => Code::Backquote,
        hid::COMMA => Code::Comma,
        hid::PERIOD => Code::Period,
        hid::SLASH => Code::Slash,
        hid::CAPS_LOCK => Code::CapsLock,

        hid::F1 => Code::F1,
        hid::F2 => Code::F2,
        hid::F3 => Code::F3,
        hid::F4 => Code::F4,
        hid::F5 => Code::F5,
        hid::F6 => Code::F6,
        hid::F7 => Code::F7,
        hid::F8 => Code::F8,
        hid::F9 => Code::F9,
        hid::F10 => Code::F10,
        hid::F11 => Code::F11,
        hid::F12 => Code::F12,

        hid::PRINT_SCREEN => Code::PrintScreen,
        hid::SCROLL_LOCK => Code::ScrollLock,
        hid::PAUSE => Code::Pause,
        hid::INSERT => Code::Insert,
        hid::HOME => Code::Home,
        hid::PAGE_UP => Code::PageUp,
        hid::DELETE_FORWARD => Code::Delete,
        hid::END => Code::End,
        hid::PAGE_DOWN => Code::PageDown,
        hid::RIGHT_ARROW => Code::ArrowRight,
        hid::LEFT_ARROW => Code::ArrowLeft,
        hid::DOWN_ARROW => Code::ArrowDown,
        hid::UP_ARROW => Code::ArrowUp,

        hid::KEYPAD_NUM_LOCK => Code::NumLock,
        hid::KEYPAD_SLASH => Code::NumpadDivide,
        hid::KEYPAD_ASTERISK => Code::NumpadMultiply,
        hid::KEYPAD_HYPHEN => Code::NumpadSubtract,
        hid::KEYPAD_PLUS => Code::NumpadAdd,
        hid::KEYPAD_ENTER => Code::NumpadEnter,
        hid::KEYPAD_1 => Code::Numpad1,
        hid::KEYPAD_2 => Code::Numpad2,
        hid::KEYPAD_3 => Code::Numpad3,
        hid::KEYPAD_4 => Code::Numpad4,
        hid::KEYPAD_5 => Code::Numpad5,
        hid::KEYPAD_6 => Code::Numpad6,
        hid::KEYPAD_7 => Code::Numpad7,
        hid::KEYPAD_8 => Code::Numpad8,
        hid::KEYPAD_9 => Code::Numpad9,
        hid::KEYPAD_0 => Code::Numpad0,
        hid::KEYPAD_PERIOD => Code::NumpadDecimal,
        hid::NON_US_BACKSLASH => Code::IntlBackslash,
        hid::APPLICATION => Code::ContextMenu,
        hid::KEYPAD_EQUAL_SIGN => Code::NumpadEqual,

        hid::F13 => Code::F13,
        hid::F14 => Code::F14,
        hid::F15 => Code::F15,
        hid::F16 => Code::F16,
        hid::F17 => Code::F17,
        hid::F18 => Code::F18,
        hid::F19 => Code::F19,
        hid::F20 => Code::F20,
        hid::F21 => Code::F21,
        hid::F22 => Code::F22,
        hid::F23 => Code::F23,
        hid::F24 => Code::F24,

        hid::MUTE => Code::AudioVolumeMute,
        hid::VOLUME_UP => Code::AudioVolumeUp,
        hid::VOLUME_DOWN => Code::AudioVolumeDown,
        hid::KEYPAD_COMMA => Code::NumpadComma,
        hid::INTERNATIONAL1 => Code::IntlRo,
        hid::INTERNATIONAL3 => Code::IntlYen,
        hid::LANG1 => Code::Lang1,
        hid::LANG2 => Code::Lang2,

        hid::LEFT_CONTROL => Code::ControlLeft,
        hid::LEFT_SHIFT => Code::ShiftLeft,
        hid::LEFT_ALT => Code::AltLeft,
        hid::LEFT_GUI => Code::MetaLeft,
        hid::RIGHT_CONTROL => Code::ControlRight,
        hid::RIGHT_SHIFT => Code::ShiftRight,
        hid::RIGHT_ALT => Code::AltRight,
        hid::RIGHT_GUI => Code::MetaRight,
        _ => Code::Unidentified,
    }
}

/// Map non-typeable named HID usages to their W3C [`Key`] before inspecting
/// `UIKey.characters` (which UIKit fills with `UIKeyInput*` sentinels for
/// navigation and function keys).
#[must_use]
pub(crate) fn hid_usage_to_key(usage: isize) -> Option<Key> {
    let named = match usage {
        hid::RETURN_OR_ENTER | hid::KEYPAD_ENTER => NamedKey::Enter,
        hid::ESCAPE => NamedKey::Escape,
        hid::DELETE_OR_BACKSPACE => NamedKey::Backspace,
        hid::TAB => NamedKey::Tab,
        hid::SPACEBAR => return Some(Key::character(" ")),
        hid::CAPS_LOCK => NamedKey::CapsLock,
        hid::F1 => NamedKey::F1,
        hid::F2 => NamedKey::F2,
        hid::F3 => NamedKey::F3,
        hid::F4 => NamedKey::F4,
        hid::F5 => NamedKey::F5,
        hid::F6 => NamedKey::F6,
        hid::F7 => NamedKey::F7,
        hid::F8 => NamedKey::F8,
        hid::F9 => NamedKey::F9,
        hid::F10 => NamedKey::F10,
        hid::F11 => NamedKey::F11,
        hid::F12 => NamedKey::F12,
        hid::F13 => NamedKey::F13,
        hid::F14 => NamedKey::F14,
        hid::F15 => NamedKey::F15,
        hid::F16 => NamedKey::F16,
        hid::F17 => NamedKey::F17,
        hid::F18 => NamedKey::F18,
        hid::F19 => NamedKey::F19,
        hid::F20 => NamedKey::F20,
        hid::F21 => NamedKey::F21,
        hid::F22 => NamedKey::F22,
        hid::F23 => NamedKey::F23,
        hid::F24 => NamedKey::F24,
        hid::PRINT_SCREEN => NamedKey::PrintScreen,
        hid::SCROLL_LOCK => NamedKey::ScrollLock,
        hid::PAUSE => NamedKey::Pause,
        hid::INSERT => NamedKey::Insert,
        hid::HOME => NamedKey::Home,
        hid::PAGE_UP => NamedKey::PageUp,
        hid::DELETE_FORWARD => NamedKey::Delete,
        hid::END => NamedKey::End,
        hid::PAGE_DOWN => NamedKey::PageDown,
        hid::RIGHT_ARROW => NamedKey::ArrowRight,
        hid::LEFT_ARROW => NamedKey::ArrowLeft,
        hid::DOWN_ARROW => NamedKey::ArrowDown,
        hid::UP_ARROW => NamedKey::ArrowUp,
        hid::KEYPAD_NUM_LOCK => NamedKey::NumLock,
        hid::APPLICATION => NamedKey::ContextMenu,
        hid::MUTE => NamedKey::AudioVolumeMute,
        hid::VOLUME_UP => NamedKey::AudioVolumeUp,
        hid::VOLUME_DOWN => NamedKey::AudioVolumeDown,
        hid::LEFT_CONTROL | hid::RIGHT_CONTROL => NamedKey::Control,
        hid::LEFT_SHIFT | hid::RIGHT_SHIFT => NamedKey::Shift,
        hid::LEFT_ALT | hid::RIGHT_ALT => NamedKey::Alt,
        hid::LEFT_GUI | hid::RIGHT_GUI => NamedKey::Meta,
        _ => return None,
    };
    Some(Key::Named(named))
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

/// Resolve a logical [`Key`] from a `UIKey`'s HID usage and character strings.
#[must_use]
pub(crate) fn extract_key(
    usage: isize,
    characters: &str,
    ignoring_modifiers: &str,
    control: bool,
) -> Key {
    if let Some(named) = hid_usage_to_key(usage) {
        return named;
    }
    let text = crate::input::apple::keys::typed_text(characters, ignoring_modifiers, control);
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
    let code = hid_usage_to_code(usage);
    let modifiers = modifier_flags_to_modifiers(modifier_bits);
    let key = extract_key(
        usage,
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
    use flui_platform::EventTime;
    use flui_platform::input::keyboard::{
        Code, Key, KeyPress, KeyState, Location, Modifiers, NamedKey,
    };

    use super::{
        PressPhase, flags, hid, hid_usage_to_code, hid_usage_to_key, modifier_flags_to_modifiers,
        translate_press,
    };

    #[test]
    fn hid_usages_map_to_w3c_codes_and_locations() {
        assert_eq!(hid_usage_to_code(hid::KEYBOARD_A), Code::KeyA);
        assert_eq!(hid_usage_to_code(hid::KEYBOARD_Z), Code::KeyZ);
        assert_eq!(hid_usage_to_code(hid::KEYBOARD_1), Code::Digit1);
        assert_eq!(hid_usage_to_code(hid::KEYBOARD_0), Code::Digit0);
        assert_eq!(hid_usage_to_code(hid::RETURN_OR_ENTER), Code::Enter);
        assert_eq!(hid_usage_to_code(hid::ESCAPE), Code::Escape);
        assert_eq!(hid_usage_to_code(hid::DELETE_OR_BACKSPACE), Code::Backspace);
        assert_eq!(hid_usage_to_code(hid::DELETE_FORWARD), Code::Delete);
        assert_eq!(hid_usage_to_code(hid::UP_ARROW), Code::ArrowUp);
        assert_eq!(hid_usage_to_code(hid::F12), Code::F12);
        assert_eq!(hid_usage_to_code(hid::F24), Code::F24);
        assert_eq!(hid_usage_to_code(hid::LEFT_GUI), Code::MetaLeft);
        assert_eq!(hid_usage_to_code(hid::RIGHT_GUI), Code::MetaRight);
        assert_eq!(hid_usage_to_code(0x0FFF), Code::Unidentified);

        assert_eq!(
            hid_usage_to_key(hid::UP_ARROW),
            Some(Key::Named(NamedKey::ArrowUp))
        );
        assert_eq!(hid_usage_to_key(hid::SPACEBAR), Some(Key::character(" ")));
        assert_eq!(hid_usage_to_key(hid::KEYBOARD_A), None);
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
            hid::KEYBOARD_C,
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
            hid::KEYBOARD_C,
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
            hid::RIGHT_GUI,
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
            hid::RIGHT_GUI,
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
}
