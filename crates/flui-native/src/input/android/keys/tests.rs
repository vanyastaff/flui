//! The decidable half of the Android backend's key translation
//! (`input::android::keys`): the Menu key arrives named, a key's
//! character is looked up without Control and Meta, so Ctrl+X reaches a
//! shortcut as `x` with Control held, and a key during a composition is the
//! input method's. The JNI
//! side runs on a device.

use crate::input::android::keys::{
    DeadChars, DeadKeyComposer, KEYCODE_MENU, MappedChar, character_meta_state, edits_text,
    key_composition, modifiers_of_meta_state, physical_key, unnamed_key,
};
use flui_platform::input::keyboard::{Code, ImeComposition, Key, Modifiers, NamedKey};

/// A key's position is what the kernel's scan code says: a French keyboard's
/// layout makes the key at Q `KEYCODE_A`, which is what it types, not where it
/// is. A press without a scan code, or with one that names no key (a
/// gamepad's), or that Android reads otherwise than a PC, is placed by its key
/// code.
#[test]
fn a_remapped_key_is_named_by_its_scan_code() {
    let by_key_code = || Code::KeyA;
    for (case, scan_code, expected) in [
        ("the key at Q on a French keyboard", 16, Code::KeyQ),
        ("Num Lock", 69, Code::NumLock),
        ("no scan code: an input method's key", 0, Code::KeyA),
        ("a gamepad's button", 0x130, Code::KeyA),
        ("a negative one", -1, Code::KeyA),
        ("a remote's Stop", 128, Code::KeyA),
        ("a headset's button", 226, Code::KeyA),
    ] {
        assert_eq!(physical_key(scan_code, by_key_code), expected, "{case}");
    }
}

/// The key-code table names none of these, and their key map gives nothing or,
/// for the numeric pad's Enter, a newline: each must arrive named. Character
/// keys stay to the key map.
///
/// Red-check: leave the numeric pad's Enter to its newline.
/// ```diff
/// src/input/android.rs
/// -            KEYCODE_DPAD_CENTER | KEYCODE_NUMPAD_ENTER => Some(NamedKey::Enter),
/// +            KEYCODE_DPAD_CENTER => Some(NamedKey::Enter),
/// ```
#[test]
fn a_key_the_table_leaves_out_is_named() {
    const KEYCODE_A: i32 = 29;
    const KEYCODE_F10: i32 = 140;
    for (keycode, named) in [
        (KEYCODE_MENU, Some(NamedKey::ContextMenu)),
        (23, Some(NamedKey::Enter)),
        (160, Some(NamedKey::Enter)),
        (28, Some(NamedKey::Clear)),
        (63, Some(NamedKey::Symbol)),
        (120, Some(NamedKey::PrintScreen)),
        (121, Some(NamedKey::Pause)),
        (174, Some(NamedKey::BrowserFavorites)),
        (259, Some(NamedKey::Help)),
        (277, Some(NamedKey::Cut)),
        (278, Some(NamedKey::Copy)),
        (279, Some(NamedKey::Paste)),
        (KEYCODE_A, None),
        (KEYCODE_F10, None),
    ] {
        assert_eq!(unnamed_key(keycode), named, "key code {keycode}");
    }
}

/// Android `KeyEvent` meta bits.
const SHIFT: u32 = 0x1 | 0x40;
const ALT: u32 = 0x2 | 0x10;
const CTRL: u32 = 0x1000 | 0x2000;
const META: u32 = 0x10000 | 0x20000;
const CAPS_LOCK: u32 = 0x0010_0000;

#[test]
fn a_character_is_looked_up_without_control_and_meta() {
    for (held, lookup) in [
        (CTRL, 0),
        (META, 0),
        (CTRL | SHIFT, SHIFT),
        (CTRL | ALT, ALT),
        (META | CAPS_LOCK, CAPS_LOCK),
        (SHIFT | ALT | CAPS_LOCK, SHIFT | ALT | CAPS_LOCK),
        (0, 0),
    ] {
        assert_eq!(
            character_meta_state(held),
            lookup,
            "meta state {held:#x} looks its character up with {lookup:#x}"
        );
    }
}

/// A key the native queue delivers while the input method composes is the
/// input method's: Escape cancels the composition, not a dialog.
#[test]
fn a_key_during_composition_is_the_input_methods() {
    assert_eq!(key_composition(true), ImeComposition::Active);
    assert_eq!(key_composition(false), ImeComposition::Inactive);
}

/// A key the input method declined while it composes is the field's when it acts
/// on text, as a Bluetooth keyboard's or a barcode scanner's letters are; Escape,
/// the modifiers and the volume keys leave the composition open.
#[test]
fn a_declined_key_that_acts_on_text_is_the_fields() {
    const DIGIT_0: i32 = 7;
    const ARROW_LEFT: i32 = 21;
    const VOLUME_UP: i32 = 24;
    const A: i32 = 29;
    const Z: i32 = 54;
    const SHIFT_LEFT: i32 = 59;
    const SPACE: i32 = 62;
    const ENTER: i32 = 66;
    const BACKSPACE: i32 = 67;
    const ESCAPE: i32 = 111;
    const CTRL_LEFT: i32 = 113;
    const NUMPAD_ENTER: i32 = 160;
    const BACK: i32 = 4;

    for key in [
        DIGIT_0,
        ARROW_LEFT,
        A,
        Z,
        SPACE,
        ENTER,
        BACKSPACE,
        NUMPAD_ENTER,
    ] {
        assert!(edits_text(key), "key code {key} acts on the text");
    }
    for key in [VOLUME_UP, SHIFT_LEFT, ESCAPE, CTRL_LEFT, KEYCODE_MENU, BACK] {
        assert!(!edits_text(key), "key code {key} leaves the composition");
    }
}

/// A stand-in for a device key map's dead-character table: acute and
/// circumflex over `e`, and the accent itself for a space or the same
/// accent again, as `KeyCharacterMap.getDeadChar` answers.
struct StandInMap;

impl DeadChars for StandInMap {
    fn dead_char(&self, accent: char, base: char) -> Option<char> {
        match (accent, base) {
            (accent, ' ') => Some(accent),
            (accent, base) if accent == base => Some(accent),
            ('´', 'e') => Some('é'),
            ('´', 'E') => Some('É'),
            ('^', 'e') => Some('ê'),
            _ => None,
        }
    }
}

/// What a hardware dead key and the keys after it type: the accent stays
/// pending, composes with the next character, and is never lost.
#[test]
fn a_hardware_dead_key_composes_with_the_next_key() {
    enum Step {
        Press(MappedChar),
        Named(NamedKey),
        /// A Control or Meta chord, or an input method starting to compose.
        Interrupt,
    }
    use MappedChar::{Accent, Text};
    use Step::{Interrupt, Named, Press};
    let rows: &[(&str, &[Step], &[Key])] = &[
        (
            "an accent then its letter",
            &[Press(Accent('´')), Press(Text('e'))],
            &[Key::Dead(Some('´')), Key::character("é")],
        ),
        (
            "shift between them keeps the accent",
            &[Press(Accent('´')), Named(NamedKey::Shift), Press(Text('E'))],
            &[Key::Dead(Some('´')), Key::character("É")],
        ),
        (
            "a pair that composes nothing types both",
            &[Press(Accent('´')), Press(Text('x'))],
            &[Key::Dead(Some('´')), Key::character("´x")],
        ),
        (
            "a space types the accent",
            &[Press(Accent('^')), Press(Text(' '))],
            &[Key::Dead(Some('^')), Key::character("^")],
        ),
        (
            "the accent twice types it",
            &[Press(Accent('´')), Press(Accent('´'))],
            &[Key::Dead(Some('´')), Key::character("´")],
        ),
        (
            "another accent replaces the pending one",
            &[Press(Accent('´')), Press(Accent('^')), Press(Text('e'))],
            &[
                Key::Dead(Some('´')),
                Key::Dead(Some('^')),
                Key::character("ê"),
            ],
        ),
        (
            "a key that types nothing drops the accent",
            &[
                Press(Accent('´')),
                Named(NamedKey::ArrowLeft),
                Press(Text('e')),
            ],
            &[Key::Dead(Some('´')), Key::character("e")],
        ),
        (
            "a key the map gives no character drops the accent",
            &[
                Press(Accent('´')),
                Press(MappedChar::Nothing),
                Press(Text('e')),
            ],
            &[
                Key::Dead(Some('´')),
                Key::Named(NamedKey::Unidentified),
                Key::character("e"),
            ],
        ),
        (
            "a Control chord drops the accent, so the shortcut fires and the next letter is bare",
            &[Press(Accent('´')), Interrupt, Press(Text('e'))],
            &[Key::Dead(Some('´')), Key::character("e")],
        ),
        (
            "an input method's composition drops the accent before its commit",
            &[Press(Accent('^')), Interrupt, Press(Text('e'))],
            &[Key::Dead(Some('^')), Key::character("e")],
        ),
        (
            "a letter with no accent pending is itself",
            &[Press(Text('e')), Press(Text('e'))],
            &[Key::character("e"), Key::character("e")],
        ),
    ];
    for (case, steps, want) in rows {
        let mut composer = DeadKeyComposer::default();
        let typed: Vec<Key> = steps
            .iter()
            .filter_map(|step| match step {
                Press(mapped) => Some(composer.press(*mapped, &StandInMap)),
                Interrupt => {
                    composer.interrupt();
                    None
                }
                Named(key) => {
                    composer.named(*key);
                    None
                }
            })
            .collect();
        assert_eq!(typed, *want, "{case}");
    }
    assert_eq!(
        DeadKeyComposer::unchanged(Accent('´')),
        Key::Dead(Some('´')),
        "a dead key's release names its accent"
    );
}

/// Every flag a meta state has of its own for a modifier or a lock is read;
/// what a side's flag adds is not a modifier FLUI names.
#[test]
fn a_meta_state_says_which_modifiers_are_held() {
    for (name, meta_state, modifiers) in [
        ("none", 0, Modifiers::NONE),
        ("Shift, left", 0x41, Modifiers::SHIFT),
        ("Ctrl, left", 0x3000, Modifiers::CONTROL),
        ("Meta, right", 0x5_0000, Modifiers::META),
        ("Sym", 0x4, Modifiers::SYMBOL),
        ("Fn", 0x8, Modifiers::FN),
        ("Caps Lock", 0x10_0000, Modifiers::CAPS_LOCK),
        ("Num Lock", 0x20_0000, Modifiers::NUM_LOCK),
        ("Scroll Lock", 0x40_0000, Modifiers::SCROLL_LOCK),
        ("Alt, left", 0x12, Modifiers::ALT),
        ("Alt, right, AltGr on some key maps", 0x22, Modifiers::ALT),
        (
            "Ctrl and Shift with Num Lock on",
            0x20_1001,
            Modifiers::CONTROL | Modifiers::SHIFT | Modifiers::NUM_LOCK,
        ),
    ] {
        assert_eq!(modifiers_of_meta_state(meta_state), modifiers, "{name}");
    }
}
