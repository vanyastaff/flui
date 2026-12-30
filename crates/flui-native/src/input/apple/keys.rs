//! What the Apple hosts decide about a keystroke from the physical key it is
//! of ([`super::super::physical_keys`]): the key it names where it types no
//! text ([`named_key`]), whether a modifier went down ([`modifier_down`]), which
//! modifiers the event's flags state ([`modifiers_of_flags`]), and
//! the text a press types ([`typed_text`]).
//!
//! Like [`crate::input::keys`], it is free of `cfg` gates and platform types:
//! the rules compile and their tests run on any host, while their callers
//! (`macos::events` and `ios_keys`) are built for one system.
//!
//! # Modifier keys
//!
//! AppKit reports modifier keys through `flagsChanged:`, not
//! `keyDown:`/`keyUp:`: the event names the key that changed and the
//! flags after the change, never whether it went down.
//! [`modifier_down`] reads that from the flags, side by side where the
//! device-dependent bits tell the left key from the right one.

#![forbid(unsafe_code)]

use flui_platform::input::keyboard::{Code, Key, Modifiers, NamedKey};

/// The key at `code`, where the event's characters do not tell it; `None`
/// means they do.
///
/// For a key that types no text AppKit and UIKit fill `characters` with a
/// control character, a scalar of the private use area (`NSUpArrowFunctionKey`
/// is `U+F700`) or a sentinel (`UIKeyInputUpArrow`), so the key is read from
/// its position. Such a key's W3C `key` is spelled as its `code`, but for the
/// keys that stand on both sides or twice and those whose legend is another.
/// Letters, digits and punctuation answer `None`: their characters follow the
/// layout and the modifiers. So do a calculator's memory keys, which have no
/// W3C `key`.
///
/// The two keys beside Space have one number each on a Japanese and a Korean
/// keyboard, and are named as the Japanese ones.
#[must_use]
pub fn named_key(code: Code) -> Option<Key> {
    let named = match code {
        Code::ShiftLeft | Code::ShiftRight => NamedKey::Shift,
        Code::ControlLeft | Code::ControlRight => NamedKey::Control,
        Code::AltLeft | Code::AltRight => NamedKey::Alt,
        Code::MetaLeft | Code::MetaRight => NamedKey::Meta,
        Code::NumpadEnter => NamedKey::Enter,
        Code::NumpadBackspace => NamedKey::Backspace,
        // Apple's systems have no Num Lock: the key at its position clears.
        Code::NumLock | Code::NumpadClear | Code::NumpadClearEntry => NamedKey::Clear,
        // The keys beside Space on a Japanese keyboard, 英数 and かな.
        Code::Lang2 => NamedKey::Eisu,
        Code::Lang1 => NamedKey::KanaMode,
        Code::Lang3 => NamedKey::Katakana,
        Code::Lang4 => NamedKey::Hiragana,
        Code::Lang5 => NamedKey::ZenkakuHankaku,
        Code::Abort => NamedKey::Cancel,
        // Space types itself, whatever modifiers are held.
        Code::Space => return Some(Key::character(" ")),
        Code::Unidentified => return None,
        other => NamedKey::from_w3c(other.as_str())?,
    };
    Some(Key::Named(named))
}

/// `NSEventModifierFlags` bits, raw (AppKit `NSEvent.h`), and the
/// device-dependent bits under them that tell the left key from the right
/// (`NX_DEVICE*KEYMASK`, IOKit `IOLLEvent.h`).
mod flags {
    pub(super) const CAPS_LOCK: usize = 1 << 16;
    pub(super) const SHIFT: usize = 1 << 17;
    pub(super) const CONTROL: usize = 1 << 18;
    pub(super) const OPTION: usize = 1 << 19;
    pub(super) const COMMAND: usize = 1 << 20;
    #[cfg(test)]
    pub(super) const NUMERIC_PAD: usize = 1 << 21;
    pub(super) const FUNCTION: usize = 1 << 23;

    pub(super) const LEFT_CONTROL: usize = 0x0001;
    pub(super) const LEFT_SHIFT: usize = 0x0002;
    pub(super) const RIGHT_SHIFT: usize = 0x0004;
    pub(super) const LEFT_COMMAND: usize = 0x0008;
    pub(super) const RIGHT_COMMAND: usize = 0x0010;
    pub(super) const LEFT_OPTION: usize = 0x0020;
    pub(super) const RIGHT_OPTION: usize = 0x0040;
    pub(super) const RIGHT_CONTROL: usize = 0x2000;
    pub(super) const DEVICE: usize = 0x207F;
}

/// Whether the modifier key at `code` is down after a `flagsChanged:`
/// whose `modifierFlags` are `modifier_flags`; `None` for a key that is
/// not a modifier.
///
/// A side's own bit decides when the event carries device-dependent bits,
/// so releasing the right Shift while the left one is held reads as a
/// release; an event that carries none falls back to the shared flag.
/// Caps Lock is down while its lock is on, so each toggle reads as one
/// press or one release.
pub fn modifier_down(code: Code, modifier_flags: usize) -> Option<bool> {
    let (side, shared) = match code {
        Code::ShiftLeft => (Some(flags::LEFT_SHIFT), flags::SHIFT),
        Code::ShiftRight => (Some(flags::RIGHT_SHIFT), flags::SHIFT),
        Code::ControlLeft => (Some(flags::LEFT_CONTROL), flags::CONTROL),
        Code::ControlRight => (Some(flags::RIGHT_CONTROL), flags::CONTROL),
        Code::AltLeft => (Some(flags::LEFT_OPTION), flags::OPTION),
        Code::AltRight => (Some(flags::RIGHT_OPTION), flags::OPTION),
        Code::MetaLeft => (Some(flags::LEFT_COMMAND), flags::COMMAND),
        Code::MetaRight => (Some(flags::RIGHT_COMMAND), flags::COMMAND),
        Code::CapsLock => (None, flags::CAPS_LOCK),
        Code::Fn => (None, flags::FUNCTION),
        _ => return None,
    };
    let bit = side
        .filter(|_| modifier_flags & flags::DEVICE != 0)
        .unwrap_or(shared);
    Some(modifier_flags & bit != 0)
}

/// The modifiers `NSEvent.modifierFlags` and `UIKey.modifierFlags` state,
/// whose bits for these five are the same.
///
/// Two flags say less than a modifier does and are left out. The numeric
/// pad's (AppKit and UIKit) says which key was pressed, not that Num Lock is
/// on; AppKit's function flag is set for an arrow or a function key pressed
/// without Fn as well.
#[must_use]
pub fn modifiers_of_flags(modifier_flags: usize) -> Modifiers {
    [
        (flags::CAPS_LOCK, Modifiers::CAPS_LOCK),
        (flags::SHIFT, Modifiers::SHIFT),
        (flags::CONTROL, Modifiers::CONTROL),
        (flags::OPTION, Modifiers::ALT),
        (flags::COMMAND, Modifiers::META),
    ]
    .into_iter()
    .filter(|(flag, _)| modifier_flags & flag != 0)
    .fold(Modifiers::NONE, |held, (_, modifier)| held | modifier)
}

/// The text a key press types, from its `characters` and its
/// `charactersIgnoringModifiers`.
///
/// `characters` is the layout's translation with every modifier applied,
/// and Control applied to a letter makes it a C0 control character
/// (Control+A is U+0001), which is no key value a shortcut can match.
/// Under Control such a character gives way to the press without its
/// modifiers, Shift kept, the way the Android backend looks the key up
/// without Control.
pub fn typed_text<'a>(characters: &'a str, ignoring_modifiers: &'a str, control: bool) -> &'a str {
    let mut chars = characters.chars();
    let control_character = matches!(
        (chars.next(), chars.next()),
        (Some('\u{0}'..='\u{1f}' | '\u{7f}'), None)
    );
    if control && control_character && !ignoring_modifiers.is_empty() {
        ignoring_modifiers
    } else {
        characters
    }
}

/// Whether a `doCommandBySelector:` callback for the key at `code` only finished
/// a dead-key composition that was active when `keyDown:` arrived, and
/// must not be delivered to the application as a key event.
///
/// On macOS, pressing Return or Cmd+Return while a dead key is marked
/// causes `interpretKeyEvents:` to commit the marked text (clearing
/// `markedRange`) and then invoke `doCommandBySelector:` on the same
/// `keyDown:` event. Delivering that event would both commit the accent
/// and trigger a newline or submit action.
#[cfg_attr(
    not(target_os = "macos"),
    allow(
        dead_code,
        reason = "off macOS the dead-key Enter rule is compiled for its tests"
    )
)]
pub(crate) const fn ends_marked_text(code: Code, had_marked_text: bool) -> bool {
    had_marked_text && matches!(code, Code::Enter | Code::NumpadEnter)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A key that types no text is named by where it is, on both Apple
    /// systems; one that types is left to its characters.
    #[test]
    fn a_key_that_types_no_text_is_named_by_its_position() {
        for (code, named) in [
            (Code::ArrowUp, NamedKey::ArrowUp),
            (Code::F1, NamedKey::F1),
            (Code::F24, NamedKey::F24),
            (Code::Backspace, NamedKey::Backspace),
            (Code::Delete, NamedKey::Delete),
            (Code::Insert, NamedKey::Insert),
            (Code::ContextMenu, NamedKey::ContextMenu),
            (Code::Enter, NamedKey::Enter),
            (Code::NumpadEnter, NamedKey::Enter),
            (Code::NumLock, NamedKey::Clear),
            (Code::ShiftRight, NamedKey::Shift),
            (Code::ControlLeft, NamedKey::Control),
            (Code::AltRight, NamedKey::Alt),
            (Code::MetaLeft, NamedKey::Meta),
            (Code::CapsLock, NamedKey::CapsLock),
            (Code::Fn, NamedKey::Fn),
            (Code::AudioVolumeMute, NamedKey::AudioVolumeMute),
            (Code::Lang1, NamedKey::KanaMode),
            (Code::Lang2, NamedKey::Eisu),
            (Code::Convert, NamedKey::Convert),
            (Code::Lang5, NamedKey::ZenkakuHankaku),
            (Code::NumpadBackspace, NamedKey::Backspace),
            (Code::NumpadClearEntry, NamedKey::Clear),
            (Code::Abort, NamedKey::Cancel),
        ] {
            assert_eq!(named_key(code), Some(Key::Named(named)), "{code:?}");
        }
        assert_eq!(named_key(Code::Space), Some(Key::character(" ")));
        for code in [
            Code::KeyA,
            Code::Digit1,
            Code::Minus,
            Code::IntlYen,
            Code::Numpad1,
            Code::NumpadAdd,
            Code::NumpadEqual,
            Code::Unidentified,
        ] {
            assert_eq!(named_key(code), None, "{code:?}");
        }
    }

    #[test]
    fn a_modifier_key_reads_its_own_side() {
        let left = flags::SHIFT | flags::LEFT_SHIFT;
        for (name, code, modifier_flags, down) in [
            ("left pressed", Code::ShiftLeft, left, Some(true)),
            (
                "right pressed while left held",
                Code::ShiftRight,
                left | flags::RIGHT_SHIFT,
                Some(true),
            ),
            (
                "right released, left held",
                Code::ShiftRight,
                left,
                Some(false),
            ),
            ("last released", Code::ShiftLeft, 0, Some(false)),
            (
                "no device bits: the shared flag",
                Code::MetaRight,
                flags::COMMAND,
                Some(true),
            ),
            ("Caps Lock on", Code::CapsLock, flags::CAPS_LOCK, Some(true)),
            ("Caps Lock off", Code::CapsLock, 0, Some(false)),
            ("Fn", Code::Fn, flags::FUNCTION, Some(true)),
            ("not a modifier", Code::KeyA, flags::SHIFT, None),
        ] {
            assert_eq!(modifier_down(code, modifier_flags), down, "{name}");
        }
    }

    #[test]
    fn an_events_flags_state_its_modifiers() {
        for (name, modifier_flags, modifiers) in [
            ("none", 0, Modifiers::NONE),
            ("Shift", flags::SHIFT, Modifiers::SHIFT),
            ("Control", flags::CONTROL, Modifiers::CONTROL),
            ("Option", flags::OPTION, Modifiers::ALT),
            ("Command", flags::COMMAND, Modifiers::META),
            ("Caps Lock", flags::CAPS_LOCK, Modifiers::CAPS_LOCK),
            (
                "Command and Shift with Caps Lock on",
                flags::COMMAND | flags::SHIFT | flags::LEFT_SHIFT | flags::CAPS_LOCK,
                Modifiers::META | Modifiers::SHIFT | Modifiers::CAPS_LOCK,
            ),
            (
                "an arrow key, which carries both flags without Fn or a lock",
                flags::FUNCTION | flags::NUMERIC_PAD,
                Modifiers::NONE,
            ),
        ] {
            assert_eq!(modifiers_of_flags(modifier_flags), modifiers, "{name}");
        }
    }

    #[test]
    fn control_types_the_key_not_a_control_character() {
        for (name, characters, ignoring, control, typed) in [
            ("Control+A", "\u{1}", "a", true, "a"),
            ("Control+Shift+A", "\u{1}", "A", true, "A"),
            ("Control+[", "\u{1b}", "[", true, "["),
            ("Control on a non-letter", "1", "1", true, "1"),
            ("no Control", "\u{1b}", "[", false, "\u{1b}"),
            ("nothing to fall back to", "\u{1}", "", true, "\u{1}"),
            ("Option layer kept", "å", "a", false, "å"),
        ] {
            assert_eq!(typed_text(characters, ignoring, control), typed, "{name}");
        }
    }

    #[test]
    fn enter_that_ends_a_dead_key_composition_is_not_dispatched() {
        for (name, code, had_marked_text, swallowed) in [
            ("Return with marked text", Code::Enter, true, true),
            (
                "Numpad Enter with marked text",
                Code::NumpadEnter,
                true,
                true,
            ),
            ("Return without marked text", Code::Enter, false, false),
            (
                "Numpad Enter without marked text",
                Code::NumpadEnter,
                false,
                false,
            ),
            ("Tab with marked text", Code::Tab, true, false),
            ("Escape with marked text", Code::Escape, true, false),
            ("Backspace with marked text", Code::Backspace, true, false),
            ("Arrow with marked text", Code::ArrowLeft, true, false),
            ("Letter with marked text", Code::KeyA, true, false),
        ] {
            assert_eq!(ends_marked_text(code, had_marked_text), swallowed, "{name}");
        }
    }
}
