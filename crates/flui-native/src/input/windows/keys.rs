//! What a Win32 key message means: which `Key` a virtual-key code falls back
//! to, whether a `WM_CHAR` burst is typeable text and how that text merges
//! into the key-down event, as pure functions over raw integers, with the
//! virtual keys and `MK_*` bits of the mouse buttons ([`MOUSE_BUTTONS`]),
//! which OLE drag and drop reads too. The scan codes are in
//! [`crate::input::physical_keys`] and the key locations in
//! [`crate::input::keys`].
//!
//! The module has no `cfg` gate and names no platform type, so its tables
//! compile and its tests run on every host.
//!
//! # The WM_CHAR pairing model
//!
//! Win32 splits one keystroke across two wire messages: `WM_KEYDOWN` carries
//! the key identity (virtual key + scancode), and `TranslateMessage` posts a
//! follow-up `WM_CHAR` carrying the fully-translated character: shift, caps
//! lock, AltGr, and dead-key composition applied, with characters outside the
//! BMP split into two `WM_CHAR`s (a UTF-16 surrogate pair). Because the
//! message loop runs `TranslateMessage` *before* `DispatchMessageW`, the
//! `WM_CHAR` burst for a keydown is already in the thread queue when the
//! window procedure sees the `WM_KEYDOWN`, so the backend drains it
//! synchronously and merges it into the keydown's `key` via
//! [`merge_wm_char`], producing ONE `KeyboardEvent` per physical press. That
//! is the contract the shared consumers are built on: text is typed from
//! `Key::Character` on a `KeyState::Down` event (`flui-widgets`'
//! `EditableText` key handler), so dispatching the character as a second,
//! separate event would double-type every key the fallback table already
//! names. winit's Windows backend performs the same merge with its own
//! queue peek (winit 0.30 `platform_impl/windows/keyboard.rs`).
//!
//! A `WM_CHAR` with no owning keydown still exists (Alt+numpad composition
//! is queued by `TranslateMessage` of the Alt *keyup*) and becomes an event of
//! its own instead of being dropped. A program that types by Unicode packets
//! (`VK_PACKET`) sends a surrogate pair as two keystrokes, each with one half.
//! [`join_wm_chars`] joins the halves on either way.

use flui_platform::input::keyboard::{Code, Key, Modifiers, NamedKey};
use flui_platform::input::pointer::PointerButton;

// Virtual-key codes, from `winuser.h`. Raw `u16` rather than the `windows`
// crate's `VIRTUAL_KEY` newtype so this module compiles on every host.
mod vk {
    pub const BACK: u16 = 0x08;
    pub const TAB: u16 = 0x09;
    pub const RETURN: u16 = 0x0D;
    pub const SHIFT: u16 = 0x10;
    pub const CONTROL: u16 = 0x11;
    pub const MENU: u16 = 0x12;
    pub const PAUSE: u16 = 0x13;
    pub const CAPITAL: u16 = 0x14;
    pub const ESCAPE: u16 = 0x1B;
    pub const SPACE: u16 = 0x20;
    pub const PRIOR: u16 = 0x21;
    pub const NEXT: u16 = 0x22;
    pub const END: u16 = 0x23;
    pub const HOME: u16 = 0x24;
    pub const LEFT: u16 = 0x25;
    pub const UP: u16 = 0x26;
    pub const RIGHT: u16 = 0x27;
    pub const DOWN: u16 = 0x28;
    pub const SNAPSHOT: u16 = 0x2C;
    pub const INSERT: u16 = 0x2D;
    pub const DELETE: u16 = 0x2E;
    pub const KEY_0: u16 = 0x30;
    pub const KEY_9: u16 = 0x39;
    pub const KEY_A: u16 = 0x41;
    pub const KEY_Z: u16 = 0x5A;
    pub const LWIN: u16 = 0x5B;
    pub const RWIN: u16 = 0x5C;
    pub const APPS: u16 = 0x5D;
    pub const NUMPAD0: u16 = 0x60;
    pub const NUMPAD9: u16 = 0x69;
    pub const MULTIPLY: u16 = 0x6A;
    pub const ADD: u16 = 0x6B;
    pub const SUBTRACT: u16 = 0x6D;
    pub const DECIMAL: u16 = 0x6E;
    pub const DIVIDE: u16 = 0x6F;
    pub const F1: u16 = 0x70;
    pub const F24: u16 = 0x87;
    pub const NUMLOCK: u16 = 0x90;
    pub const SCROLL: u16 = 0x91;
    pub const LSHIFT: u16 = 0xA0;
    pub const RSHIFT: u16 = 0xA1;
    pub const LCONTROL: u16 = 0xA2;
    pub const RCONTROL: u16 = 0xA3;
    pub const LMENU: u16 = 0xA4;
    pub const RMENU: u16 = 0xA5;
    pub const OEM_1: u16 = 0xBA;
    pub const OEM_PLUS: u16 = 0xBB;
    pub const OEM_COMMA: u16 = 0xBC;
    pub const OEM_MINUS: u16 = 0xBD;
    pub const OEM_PERIOD: u16 = 0xBE;
    pub const OEM_2: u16 = 0xBF;
    pub const OEM_3: u16 = 0xC0;
    /// The separator of a Brazilian keyboard's number pad.
    pub const ABNT_C2: u16 = 0xC2;
    pub const OEM_4: u16 = 0xDB;
    pub const OEM_5: u16 = 0xDC;
    pub const OEM_6: u16 = 0xDD;
    pub const OEM_7: u16 = 0xDE;
    pub const OEM_8: u16 = 0xDF;
    pub const OEM_102: u16 = 0xE2;
    pub const PROCESSKEY: u16 = 0xE5;
    pub const PACKET: u16 = 0xE7;
}

/// One mouse button as Win32 names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MouseButtonCodes {
    /// Its virtual-key code (`VK_*`).
    pub virtual_key: u16,
    /// The `MK_*` bit a mouse message's `WPARAM` and OLE's key state carry
    /// for it.
    pub key_state_bit: u32,
    /// The button it is.
    pub button: PointerButton,
}

/// Each mouse button's Win32 codes. The Win32 input reads the buttons a
/// message holds from it, and OLE drag and drop the buttons whose release
/// drops a session.
pub const MOUSE_BUTTONS: [MouseButtonCodes; 5] = [
    // VK_LBUTTON, MK_LBUTTON
    MouseButtonCodes {
        virtual_key: 0x01,
        key_state_bit: 0x0001,
        button: PointerButton::PRIMARY,
    },
    // VK_RBUTTON, MK_RBUTTON
    MouseButtonCodes {
        virtual_key: 0x02,
        key_state_bit: 0x0002,
        button: PointerButton::SECONDARY,
    },
    // VK_MBUTTON, MK_MBUTTON
    MouseButtonCodes {
        virtual_key: 0x04,
        key_state_bit: 0x0010,
        button: PointerButton::AUXILIARY,
    },
    // VK_XBUTTON1, MK_XBUTTON1
    MouseButtonCodes {
        virtual_key: 0x05,
        key_state_bit: 0x0020,
        button: PointerButton::BACK,
    },
    // VK_XBUTTON2, MK_XBUTTON2
    MouseButtonCodes {
        virtual_key: 0x06,
        key_state_bit: 0x0040,
        button: PointerButton::FORWARD,
    },
];

/// Split a `WM_KEYDOWN`/`WM_KEYUP` `lParam` into the fields the translation
/// needs: the 8-bit scancode (bits 16–23), the extended-key flag (bit 24,
/// the `E0` prefix that distinguishes e.g. arrow keys from the numpad), and
/// the previous-key-state repeat flag (bit 30, meaningful on keydown only).
///
/// Layout per the `WM_KEYDOWN` docs:
/// <https://learn.microsoft.com/en-us/windows/win32/inputdev/wm-keydown>
pub fn parse_key_lparam(lparam: isize) -> (u16, bool, bool) {
    let scancode = ((lparam >> 16) & 0xFF) as u16;
    let extended = (lparam >> 24) & 1 == 1;
    let repeat = (lparam >> 30) & 1 == 1;
    (scancode, extended, repeat)
}

/// The scancode and the extended flag in what `MapVirtualKeyW` answers for
/// `MAPVK_VK_TO_VSC_EX`: the scancode, under the prefix of an extended one.
/// Pause, which a keyboard sends as `E1 1D 45`, is answered by its first two
/// bytes, and its messages carry the last.
pub fn mapped_scan_code(mapped: u32) -> (u16, bool) {
    const PAUSE: u32 = 0xE11D;
    if mapped == PAUSE {
        return (0x45, false);
    }
    ((mapped & 0xFF) as u16, mapped >> 8 == 0xE0)
}

/// The modifiers a message was sent with, where `state` is `GetKeyState`: a
/// key is held while its high-order bit is set, and a lock is on while its
/// low-order bit is.
///
/// AltGr reads as Control and Alt, as Windows reports it, never as
/// [`Modifiers::ALT_GRAPH`]: the two keys held at once read the same. No key
/// state tells of Fn, which a keyboard keeps to itself.
#[must_use]
pub fn modifiers_of_key_states(state: impl Fn(u16) -> i16) -> Modifiers {
    let held = [
        (vk::SHIFT, Modifiers::SHIFT),
        (vk::CONTROL, Modifiers::CONTROL),
        (vk::MENU, Modifiers::ALT),
        (vk::LWIN, Modifiers::META),
        (vk::RWIN, Modifiers::META),
    ]
    .into_iter()
    .filter(|(key, _)| state(*key) < 0);
    let on = [
        (vk::CAPITAL, Modifiers::CAPS_LOCK),
        (vk::NUMLOCK, Modifiers::NUM_LOCK),
        (vk::SCROLL, Modifiers::SCROLL_LOCK),
    ]
    .into_iter()
    .filter(|(key, _)| state(*key) & 1 != 0);
    held.chain(on)
        .fold(Modifiers::NONE, |all, (_, modifier)| all | modifier)
}

/// The letter outside ASCII that a system keydown typed, from the UTF-16 units
/// of the `WM_SYSCHAR` burst queued for it: "ф" for Alt+Ф, where the virtual
/// key says "a". An ASCII character is left to the virtual key, which names
/// the same key with Alt and without it.
pub fn letter_under_alt(units: impl IntoIterator<Item = u16>) -> Option<String> {
    let typed: String = char::decode_utf16(units).collect::<Result<_, _>>().ok()?;
    let is_letter = !typed.is_empty() && typed.chars().all(char::is_alphabetic);
    (is_letter && !typed.is_ascii()).then_some(typed)
}

/// F1 to F24, in virtual-key order.
const FUNCTIONS: [NamedKey; 24] = [
    NamedKey::F1,
    NamedKey::F2,
    NamedKey::F3,
    NamedKey::F4,
    NamedKey::F5,
    NamedKey::F6,
    NamedKey::F7,
    NamedKey::F8,
    NamedKey::F9,
    NamedKey::F10,
    NamedKey::F11,
    NamedKey::F12,
    NamedKey::F13,
    NamedKey::F14,
    NamedKey::F15,
    NamedKey::F16,
    NamedKey::F17,
    NamedKey::F18,
    NamedKey::F19,
    NamedKey::F20,
    NamedKey::F21,
    NamedKey::F22,
    NamedKey::F23,
    NamedKey::F24,
];

/// The virtual keys that type nothing beside those [`vk_to_key`] spells out,
/// with the W3C key of each
/// (<https://learn.microsoft.com/en-us/windows/win32/inputdev/virtual-key-codes>).
///
/// `VK_KANA` (0x15) and `VK_KANJI` (0x19) are left out: a Korean keyboard sends
/// the same two for Hangul and Hanja.
const NAMED: &[(u16, NamedKey)] = &[
    (0x03, NamedKey::Cancel),
    (0x0C, NamedKey::Clear),
    (0x17, NamedKey::JunjaMode),
    (0x18, NamedKey::FinalMode),
    (0x1C, NamedKey::Convert),
    (0x1D, NamedKey::NonConvert),
    (0x1E, NamedKey::Accept),
    (0x1F, NamedKey::ModeChange),
    (0x29, NamedKey::Select),
    (0x2A, NamedKey::Print),
    (0x2B, NamedKey::Execute),
    (0x2F, NamedKey::Help),
    (0x5F, NamedKey::Standby),
    (0xA6, NamedKey::BrowserBack),
    (0xA7, NamedKey::BrowserForward),
    (0xA8, NamedKey::BrowserRefresh),
    (0xA9, NamedKey::BrowserStop),
    (0xAA, NamedKey::BrowserSearch),
    (0xAB, NamedKey::BrowserFavorites),
    (0xAC, NamedKey::BrowserHome),
    (0xAD, NamedKey::AudioVolumeMute),
    (0xAE, NamedKey::AudioVolumeDown),
    (0xAF, NamedKey::AudioVolumeUp),
    (0xB0, NamedKey::MediaTrackNext),
    (0xB1, NamedKey::MediaTrackPrevious),
    (0xB2, NamedKey::MediaStop),
    (0xB3, NamedKey::MediaPlayPause),
    (0xB4, NamedKey::LaunchMail),
    (0xB5, NamedKey::LaunchMediaPlayer),
    (0xB6, NamedKey::LaunchApplication1),
    (0xB7, NamedKey::LaunchApplication2),
    (0xF6, NamedKey::Attn),
    (0xF7, NamedKey::CrSel),
    (0xF8, NamedKey::ExSel),
    (0xF9, NamedKey::EraseEof),
    (0xFA, NamedKey::Play),
    (0xFB, NamedKey::ZoomToggle),
];

/// Whether `vk_code` is a punctuation key, whose character only the layout
/// knows: `VK_OEM_PLUS` types "+" in Germany and "=" in the United States, and
/// `VK_OEM_3` is "ö" there and "`" here.
///
/// A chord that types nothing asks the layout for it
/// (`Ctrl++` zooms in wherever "+" is), as X11 and Wayland report a chord by
/// what the layout puts on the key.
#[must_use]
pub fn is_named_by_layout(vk_code: u16) -> bool {
    matches!(vk_code, vk::OEM_1..=vk::ABNT_C2 | vk::OEM_4..=vk::OEM_8 | vk::OEM_102)
}

/// The layout-independent `Key` a virtual-key code falls back to when no
/// `WM_CHAR` text is available for the event: key-ups, and chords whose
/// translation is a control character (Ctrl+S delivers `WM_CHAR` `0x13`,
/// which [`wm_char_text`] rejects, so shortcut matching still sees `"s"`).
///
/// `shift` upcases the letter fallbacks so a Ctrl+Shift+S chord reports
/// `"S"`, matching the W3C `key` value and winit's
/// `logical_key`. Punctuation (`OEM_*`) uses the US-layout positions, for a
/// release and where the layout answers nothing: a chord asks the layout first
/// ([`is_named_by_layout`]).
pub fn vk_to_key(vk_code: u16, shift: bool) -> Key {
    use Key as K;

    match vk_code {
        vk::RETURN => K::Named(NamedKey::Enter),
        vk::TAB => K::Named(NamedKey::Tab),
        vk::SPACE => K::character(" "),
        vk::BACK => K::Named(NamedKey::Backspace),
        vk::DELETE => K::Named(NamedKey::Delete),
        vk::ESCAPE => K::Named(NamedKey::Escape),

        vk::LEFT => K::Named(NamedKey::ArrowLeft),
        vk::RIGHT => K::Named(NamedKey::ArrowRight),
        vk::UP => K::Named(NamedKey::ArrowUp),
        vk::DOWN => K::Named(NamedKey::ArrowDown),

        vk::HOME => K::Named(NamedKey::Home),
        vk::END => K::Named(NamedKey::End),
        vk::PRIOR => K::Named(NamedKey::PageUp),
        vk::NEXT => K::Named(NamedKey::PageDown),
        vk::INSERT => K::Named(NamedKey::Insert),

        vk::CAPITAL => K::Named(NamedKey::CapsLock),
        vk::NUMLOCK => K::Named(NamedKey::NumLock),
        vk::SCROLL => K::Named(NamedKey::ScrollLock),
        vk::SNAPSHOT => K::Named(NamedKey::PrintScreen),
        vk::PAUSE => K::Named(NamedKey::Pause),
        vk::APPS => K::Named(NamedKey::ContextMenu),

        // WM_KEYDOWN delivers the GENERIC modifier VKs (VK_SHIFT etc.);
        // the left/right VKs only appear via GetKeyState-style queries,
        // but both spellings map to the same W3C `key` value anyway:
        // sidedness is the `code`'s job.
        vk::SHIFT | vk::LSHIFT | vk::RSHIFT => K::Named(NamedKey::Shift),
        vk::CONTROL | vk::LCONTROL | vk::RCONTROL => K::Named(NamedKey::Control),
        vk::MENU | vk::LMENU | vk::RMENU => K::Named(NamedKey::Alt),
        vk::LWIN | vk::RWIN => K::Named(NamedKey::Meta),

        // VK_A..=VK_Z are the ASCII uppercase letters.
        c @ vk::KEY_A..=vk::KEY_Z => {
            let ch = if shift {
                c as u8 as char
            } else {
                (c as u8 as char).to_ascii_lowercase()
            };
            let mut buf = [0_u8; 4];
            K::character(ch.encode_utf8(&mut buf))
        }
        // VK_0..=VK_9 are the ASCII digits. Their shifted values are
        // layout-dependent, so no `shift` handling: the WM_CHAR merge is
        // what delivers `!`/`@`/… on a real press.
        c @ vk::KEY_0..=vk::KEY_9 => {
            let mut buf = [0_u8; 4];
            K::character((c as u8 as char).encode_utf8(&mut buf))
        }

        // Numpad digits and operators (delivered with NumLock on).
        c @ vk::NUMPAD0..=vk::NUMPAD9 => {
            let mut buf = [0_u8; 4];
            K::character(((b'0' + (c - vk::NUMPAD0) as u8) as char).encode_utf8(&mut buf))
        }
        vk::MULTIPLY => K::character("*"),
        vk::ADD => K::character("+"),
        vk::SUBTRACT => K::character("-"),
        vk::DECIMAL => K::character("."),
        vk::DIVIDE => K::character("/"),

        c @ vk::F1..=vk::F24 => K::Named(FUNCTIONS[usize::from(c - vk::F1)]),

        // OEM punctuation, US-layout positions (unshifted).
        vk::OEM_1 => K::character(";"),
        vk::OEM_PLUS => K::character("="),
        vk::OEM_COMMA => K::character(","),
        vk::OEM_MINUS => K::character("-"),
        vk::OEM_PERIOD => K::character("."),
        vk::OEM_2 => K::character("/"),
        vk::OEM_3 => K::character("`"),
        vk::OEM_4 => K::character("["),
        vk::OEM_5 | vk::OEM_102 => K::character("\\"),
        vk::OEM_6 => K::character("]"),
        vk::OEM_7 => K::character("'"),

        other => K::Named(
            NAMED
                .iter()
                .find(|(vk, _)| *vk == other)
                .map_or(NamedKey::Unidentified, |(_, key)| *key),
        ),
    }
}

/// The location of a character that no key typed (Win32's Alt+numpad text,
/// a directly sent `WM_CHAR`): the standard one, the place of a code no row
/// names.
#[cfg(any(windows, test))]
pub(crate) const CHARACTER_WITHOUT_A_KEY: flui_platform::input::keyboard::Location =
    flui_platform::input::keyboard::Location::Standard;

/// Whether a key message whose virtual key is `vk_code` reports a key an
/// input method already took (`VK_PROCESSKEY`).
///
/// Such a key is not the application's: the input method turned it into
/// composition, whose result reaches the field through the input method's
/// own route (TSF's text store, or the `WM_CHAR`s a legacy input method
/// posts for its result). Reported as a key as well, it would be a second
/// producer for one press (ADR-0069), so it produces no key at all, neither
/// a character nor a named key. The window keeps which presses it took by
/// scancode: their release is no key either, while a press it delivered is
/// released even when the release reports `VK_PROCESSKEY`.
pub fn taken_by_input_method(vk_code: u16) -> bool {
    vk_code == vk::PROCESSKEY
}

/// Whether `vk_code` is the Print Screen key, which Windows tells the release
/// of alone.
pub fn is_print_screen(vk_code: u16) -> bool {
    vk_code == vk::SNAPSHOT
}

/// Whether a key message whose virtual key is `vk_code` carries a UTF-16 unit a
/// program typed (`SendInput` with `KEYEVENTF_UNICODE`) and no key.
pub fn is_typed_unit(vk_code: u16) -> bool {
    vk_code == vk::PACKET
}

/// Decode a keydown's `WM_CHAR` burst (the UTF-16 code units of every
/// `WM_CHAR` `TranslateMessage` queued for it, in order) into typeable text.
///
/// Returns `None`, which keeps the virtual-key fallback, when the burst
/// is empty (no translation: arrows, F-keys, dead-key presses), is not valid
/// UTF-16 (a stranded surrogate half), or contains any control character:
/// Ctrl+letter chords translate to C0 codes (Ctrl+S → `0x13`), and Enter /
/// Tab / Backspace / Escape translate to `\r` / `\t` / `0x08` / `0x1B`,
/// none of which are text: the named-key or letter fallback is the right
/// event for all of them.
pub fn wm_char_text(units: &[u16]) -> Option<String> {
    if units.is_empty() {
        return None;
    }
    let text = String::from_utf16(units).ok()?;
    if text.chars().any(char::is_control) {
        return None;
    }
    Some(text)
}

/// The merge decision itself: translated `WM_CHAR` text wins over the
/// case-folded virtual-key fallback; absent (or rejected) text keeps the
/// fallback. This one line is why Shift+A types `A` while Ctrl+S still
/// matches a `"s"` shortcut.
pub fn merge_wm_char(fallback: Key, text: Option<String>) -> Key {
    match text {
        Some(text) => Key::character(text),
        None => fallback,
    }
}

/// The complete `key` decision for a Win32 keydown: the [`merge_wm_char`]
/// merge, plus the Alt+numpad composition guard.
///
/// While Alt is held without Ctrl, a numpad-digit keydown that produced no
/// `WM_CHAR` is a step of Windows' Alt+numpad character entry, not a
/// keystroke of its own: the digits type nothing (their character arrives
/// composed, as an out-of-band `WM_CHAR` on Alt release), so surfacing the
/// digit fallback would type
/// `65` before Alt+65's `A`, and, because NumLock-off composition reports
/// the navigation VKs on the same physical keys, surfacing a `Home`/arrow
/// fallback would fire caret movement mid-composition. Such a keydown
/// reports `Unidentified` instead. The guard is keyed on the physical
/// numpad cluster (`Code::Numpad0..=Numpad9`), which is NumLock-invariant;
/// Ctrl+Alt is excluded because that chord is AltGr, whose translated text
/// arrives on the keydown itself and must keep winning.
pub fn key_for_keydown(
    fallback: Key,
    text: Option<String>,
    alt: bool,
    ctrl: bool,
    code: Code,
) -> Key {
    let numpad_digit = matches!(
        code,
        Code::Numpad0
            | Code::Numpad1
            | Code::Numpad2
            | Code::Numpad3
            | Code::Numpad4
            | Code::Numpad5
            | Code::Numpad6
            | Code::Numpad7
            | Code::Numpad8
            | Code::Numpad9
    );
    if alt && !ctrl && text.is_none() && numpad_digit {
        return Key::Named(NamedKey::Unidentified);
    }
    merge_wm_char(fallback, text)
}

/// Join the units of a keystroke's `WM_CHAR`s, or of one with no keydown of its
/// own, to `held`, the high surrogate the ones before them ended with.
///
/// Answers the high surrogate these end with, held for the low half that
/// follows, and the text of the rest, as [`wm_char_text`] decodes it. A half
/// whose other half did not come types nothing, and does not cost the
/// characters after it.
pub fn join_wm_chars(held: Option<u16>, units: &[u16]) -> (Option<u16>, Option<String>) {
    const HIGH: std::ops::RangeInclusive<u16> = 0xD800..=0xDBFF;
    const LOW: std::ops::RangeInclusive<u16> = 0xDC00..=0xDFFF;
    let (whole, next) = match units {
        [whole @ .., last] if HIGH.contains(last) => (whole, Some(*last)),
        _ => (units, None),
    };
    let text = match (held, whole.first()) {
        (Some(high), Some(low)) if LOW.contains(low) => wm_char_text(&[&[high], whole].concat()),
        _ => wm_char_text(whole),
    };
    (next, text)
}

#[cfg(test)]
mod mapped {
    use super::mapped_scan_code;

    /// What `MapVirtualKeyW` answers for a virtual key: a scancode, one under
    /// the prefix of an extended key, Pause's first two bytes, or nothing.
    #[test]
    fn a_mapped_virtual_key_has_the_scan_code_its_messages_carry() {
        for (mapped, scan_code) in [
            (0x1E, (0x1E, false)),
            (0xE04D, (0x4D, true)),
            (0xE11D, (0x45, false)),
            (0, (0, false)),
        ] {
            assert_eq!(mapped_scan_code(mapped), scan_code, "{mapped:#x}");
        }
    }
}

#[cfg(test)]
mod system_char {
    use super::letter_under_alt;

    #[test]
    fn a_letter_under_alt_is_the_layouts_where_it_is_not_latin() {
        for (typed, letter) in [
            ("ф", Some("ф")),
            ("ü", Some("ü")),
            ("f", None),
            (" ", None),
            ("€", None),
            ("", None),
        ] {
            let heard = letter_under_alt(typed.encode_utf16());
            assert_eq!(heard.as_deref(), letter, "{typed:?}");
        }
        assert_eq!(letter_under_alt([0xD83D]), None, "half a character");
    }
}

#[cfg(test)]
mod input_method {
    use super::taken_by_input_method;

    #[test]
    fn a_processkey_keydown_produces_no_key() {
        let rows: [(&str, u16, bool); 6] = [
            ("VK_PROCESSKEY", 0xE5, true),
            ("VK_PACKET, a character SendInput typed", 0xE7, false),
            ("the A key", 0x41, false),
            ("Space, which converts a composition", 0x20, false),
            ("VK_ICO_00, just before", 0xE4, false),
            ("VK_ICO_CLEAR, just after", 0xE6, false),
        ];
        let failed: Vec<&str> = rows
            .iter()
            .filter(|(_, vk, taken)| taken_by_input_method(*vk) != *taken)
            .map(|(name, ..)| *name)
            .collect();
        assert!(failed.is_empty(), "failing rows: {failed:?}");
    }
}

#[cfg(test)]
mod surrogates {
    use super::join_wm_chars;

    /// 😀 is `D83D DE00`. Red-check: decode each keystroke's units alone, and a
    /// pair sent as two packets types nothing.
    /// ```diff
    /// src/input/windows/keys.rs
    /// -        (Some(high), Some(low)) if LOW.contains(low) => wm_char_text(&[&[high], whole].concat()),
    /// ```
    #[test]
    fn halves_that_come_apart_are_joined() {
        /// The half kept for the next message, and the text typed.
        type Joined = (Option<u16>, Option<&'static str>);
        let (high, low, a) = (0xD83D, 0xDE00, u16::from(b'a'));
        let rows: [(&str, Option<u16>, &[u16], Joined); 9] = [
            ("the first half", None, &[high], (Some(high), None)),
            ("the second half", Some(high), &[low], (None, Some("😀"))),
            ("a pair at once", None, &[high, low], (None, Some("😀"))),
            ("a low half alone", None, &[low], (None, None)),
            (
                "a letter after a high half",
                Some(high),
                &[a],
                (None, Some("a")),
            ),
            ("another high half", Some(high), &[high], (Some(high), None)),
            (
                "a letter and a high half",
                None,
                &[a, high],
                (Some(high), Some("a")),
            ),
            (
                "a pair and a high half",
                Some(high),
                &[low, high],
                (Some(high), Some("😀")),
            ),
            ("nothing", Some(high), &[], (None, None)),
        ];
        for (name, held, units, joined) in rows {
            let (kept, text) = join_wm_chars(held, units);
            assert_eq!((kept, text.as_deref()), joined, "{name}");
        }
    }
}

#[cfg(test)]
#[test]
fn key_states_say_which_modifiers_are_held_and_which_locks_are_on() {
    /// Virtual keys and what `GetKeyState` answers for each; 0 for the rest.
    type States = &'static [(u16, i16)];
    const HELD: i16 = i16::MIN;
    const ON: i16 = 1;
    let cases: [(&str, States, Modifiers); 9] = [
        ("nothing", &[], Modifiers::NONE),
        ("Shift", &[(vk::SHIFT, HELD)], Modifiers::SHIFT),
        ("either logo key", &[(vk::RWIN, HELD)], Modifiers::META),
        (
            "a held key's toggle bit is no lock",
            &[(vk::CONTROL, ON), (vk::LWIN, ON)],
            Modifiers::NONE,
        ),
        ("Caps Lock", &[(vk::CAPITAL, ON)], Modifiers::CAPS_LOCK),
        ("Num Lock", &[(vk::NUMLOCK, ON)], Modifiers::NUM_LOCK),
        ("Scroll Lock", &[(vk::SCROLL, ON)], Modifiers::SCROLL_LOCK),
        (
            "a lock key held as it turns its lock off",
            &[(vk::CAPITAL, HELD)],
            Modifiers::NONE,
        ),
        (
            "AltGr",
            &[
                (vk::CONTROL, HELD),
                (vk::LCONTROL, HELD),
                (vk::MENU, HELD),
                (vk::RMENU, HELD),
            ],
            Modifiers::CONTROL | Modifiers::ALT,
        ),
    ];
    for (name, states, modifiers) in cases {
        let state = |key| {
            let of_key = states.iter().find(|(of, _)| *of == key);
            of_key.map_or(0, |(_, state)| *state)
        };
        assert_eq!(modifiers_of_key_states(state), modifiers, "{name}");
    }
}

#[cfg(test)]
mod virtual_keys {
    use super::{Key, NamedKey, is_named_by_layout, vk_to_key};

    /// The function keys past F12, the media keys and the others that type
    /// nothing are named, as X11 and Wayland name them.
    ///
    /// Red-check:
    /// ```diff
    /// src/input/windows/keys.rs
    /// -        c @ vk::F1..=vk::F24 => K::Named(FUNCTIONS[usize::from(c - vk::F1)]),
    /// +        c @ vk::F1..=0x7B => K::Named(FUNCTIONS[usize::from(c - vk::F1)]),
    /// ```
    #[test]
    fn a_key_that_types_nothing_is_named() {
        for (vk, key) in [
            (0x70, NamedKey::F1),
            (0x7B, NamedKey::F12),
            (0x7C, NamedKey::F13),
            (0x87, NamedKey::F24),
            // F24 is the last there is.
            (0x88, NamedKey::Unidentified),
            (0x0C, NamedKey::Clear),
            (0x2F, NamedKey::Help),
            (0xA6, NamedKey::BrowserBack),
            (0xAD, NamedKey::AudioVolumeMute),
            (0xB3, NamedKey::MediaPlayPause),
            (0xB7, NamedKey::LaunchApplication2),
        ] {
            assert_eq!(vk_to_key(vk, false), Key::Named(key), "{vk:#x}");
        }
    }

    /// The layout is asked for the punctuation keys alone: letters and digits
    /// keep their virtual key, so Ctrl+C is "c" on a Russian layout and Ctrl+1
    /// is "1" on a French one.
    #[test]
    fn the_layout_names_the_punctuation_keys_alone() {
        for vk in (0xBA..=0xC2).chain(0xDB..=0xDF).chain([0xE2]) {
            assert!(is_named_by_layout(vk), "{vk:#x}");
        }
        for vk in [0x20, 0x30, 0x39, 0x41, 0x5A, 0x6B, 0x70, 0xB7, 0xE5, 0xE7] {
            assert!(!is_named_by_layout(vk), "{vk:#x}");
        }
    }
}
