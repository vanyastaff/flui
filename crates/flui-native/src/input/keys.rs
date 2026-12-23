//! The key rules every backend shares: the one table of key locations
//! (`location_of_number`, [`location_for_code`]), the PC scancode table that
//! Win32 and the Linux hosts name a physical key by ([`scancode_to_code`]),
//! the character a held key was pressed as (`PressedAs`) and the adapter from
//! `keyboard-types` the Android host reads its keys through.
//!
//! What one platform alone says about a key is in that platform's own `keys`
//! module: [`super::windows::keys`], [`super::apple::keys`],
//! [`super::android::keys`] and [`super::web::keys`].
//!
//! The tables have no `cfg` gate and name no platform type, so they compile
//! and their tests run on every host.

use flui_platform::input::keyboard::{Code, Location};

#[cfg(any(native_loop, test))]
mod pressed_as;
#[cfg(native_loop)]
pub(crate) use pressed_as::PressedAs;

/// Map a Win32 Set-1 make scancode (+ the lParam extended flag) to the W3C
/// `code` value naming the physical key.
///
/// The table follows the W3C registry
/// (<https://www.w3.org/TR/uievents-code/>) as implemented by winit's
/// Windows backend and Firefox's `NativeKeyToDOMCodeName.h`, including the
/// legacy quirks those sources agree on: `Pause` reports `0x45`
/// (`0xE046` when Ctrl is held), `NumLock` reports the *extended* `0xE045`,
/// and `PrintScreen` reports `0xE037` (`0x54` when Alt is held).
pub fn scancode_to_code(scancode: u16, extended: bool) -> Code {
    let ext_scancode = if extended {
        0xE000 | u32::from(scancode)
    } else {
        u32::from(scancode)
    };

    match ext_scancode {
        0x0001 => Code::Escape,
        0x0002 => Code::Digit1,
        0x0003 => Code::Digit2,
        0x0004 => Code::Digit3,
        0x0005 => Code::Digit4,
        0x0006 => Code::Digit5,
        0x0007 => Code::Digit6,
        0x0008 => Code::Digit7,
        0x0009 => Code::Digit8,
        0x000A => Code::Digit9,
        0x000B => Code::Digit0,
        0x000C => Code::Minus,
        0x000D => Code::Equal,
        0x000E => Code::Backspace,
        0x000F => Code::Tab,
        0x0010 => Code::KeyQ,
        0x0011 => Code::KeyW,
        0x0012 => Code::KeyE,
        0x0013 => Code::KeyR,
        0x0014 => Code::KeyT,
        0x0015 => Code::KeyY,
        0x0016 => Code::KeyU,
        0x0017 => Code::KeyI,
        0x0018 => Code::KeyO,
        0x0019 => Code::KeyP,
        0x001A => Code::BracketLeft,
        0x001B => Code::BracketRight,
        0x001C => Code::Enter,
        0x001D => Code::ControlLeft,
        0x001E => Code::KeyA,
        0x001F => Code::KeyS,
        0x0020 => Code::KeyD,
        0x0021 => Code::KeyF,
        0x0022 => Code::KeyG,
        0x0023 => Code::KeyH,
        0x0024 => Code::KeyJ,
        0x0025 => Code::KeyK,
        0x0026 => Code::KeyL,
        0x0027 => Code::Semicolon,
        0x0028 => Code::Quote,
        0x0029 => Code::Backquote,
        0x002A => Code::ShiftLeft,
        0x002B => Code::Backslash,
        0x002C => Code::KeyZ,
        0x002D => Code::KeyX,
        0x002E => Code::KeyC,
        0x002F => Code::KeyV,
        0x0030 => Code::KeyB,
        0x0031 => Code::KeyN,
        0x0032 => Code::KeyM,
        0x0033 => Code::Comma,
        0x0034 => Code::Period,
        0x0035 => Code::Slash,
        0x0036 => Code::ShiftRight,
        0x0037 => Code::NumpadMultiply,
        0x0038 => Code::AltLeft,
        0x0039 => Code::Space,
        0x003A => Code::CapsLock,
        0x003B => Code::F1,
        0x003C => Code::F2,
        0x003D => Code::F3,
        0x003E => Code::F4,
        0x003F => Code::F5,
        0x0040 => Code::F6,
        0x0041 => Code::F7,
        0x0042 => Code::F8,
        0x0043 => Code::F9,
        0x0044 => Code::F10,
        // 0xE046 is the make code the same key reports while Ctrl is held
        // (Ctrl+Pause = Break).
        0x0045 | 0xE046 => Code::Pause,
        0x0046 => Code::ScrollLock,
        0x0047 => Code::Numpad7,
        0x0048 => Code::Numpad8,
        0x0049 => Code::Numpad9,
        0x004A => Code::NumpadSubtract,
        0x004B => Code::Numpad4,
        0x004C => Code::Numpad5,
        0x004D => Code::Numpad6,
        0x004E => Code::NumpadAdd,
        0x004F => Code::Numpad1,
        0x0050 => Code::Numpad2,
        0x0051 => Code::Numpad3,
        0x0052 => Code::Numpad0,
        0x0053 => Code::NumpadDecimal,
        // 0x54 is the make code the same key reports while Alt is held
        // (Alt+PrintScreen = SysRq); 0xE037 is the ordinary press.
        0x0054 | 0xE037 => Code::PrintScreen,
        0x0056 => Code::IntlBackslash,
        0x0057 => Code::F11,
        0x0058 => Code::F12,
        0x0059 => Code::NumpadEqual,
        0x0064 => Code::F13,
        0x0065 => Code::F14,
        0x0066 => Code::F15,
        0x0067 => Code::F16,
        0x0068 => Code::F17,
        0x0069 => Code::F18,
        0x006A => Code::F19,
        0x006B => Code::F20,
        0x006C => Code::F21,
        0x006D => Code::F22,
        0x006E => Code::F23,
        0x0070 => Code::KanaMode,
        0x0071 => Code::Lang2,
        0x0072 => Code::Lang1,
        0x0073 => Code::IntlRo,
        0x0076 => Code::F24,
        0x0079 => Code::Convert,
        0x007B => Code::NonConvert,
        0x007D => Code::IntlYen,
        0x007E => Code::NumpadComma,

        0xE010 => Code::MediaTrackPrevious,
        0xE019 => Code::MediaTrackNext,
        0xE01C => Code::NumpadEnter,
        0xE01D => Code::ControlRight,
        0xE020 => Code::AudioVolumeMute,
        0xE021 => Code::LaunchApp2,
        0xE022 => Code::MediaPlayPause,
        0xE024 => Code::MediaStop,
        0xE02E => Code::AudioVolumeDown,
        0xE030 => Code::AudioVolumeUp,
        0xE032 => Code::BrowserHome,
        0xE035 => Code::NumpadDivide,
        0xE038 => Code::AltRight,
        0xE045 => Code::NumLock,
        0xE047 => Code::Home,
        0xE048 => Code::ArrowUp,
        0xE049 => Code::PageUp,
        0xE04B => Code::ArrowLeft,
        0xE04D => Code::ArrowRight,
        0xE04F => Code::End,
        0xE050 => Code::ArrowDown,
        0xE051 => Code::PageDown,
        0xE052 => Code::Insert,
        0xE053 => Code::Delete,
        0xE05B => Code::MetaLeft,
        0xE05C => Code::MetaRight,
        0xE05D => Code::ContextMenu,
        0xE05E => Code::Power,
        0xE065 => Code::BrowserSearch,
        0xE066 => Code::BrowserFavorites,
        0xE067 => Code::BrowserRefresh,
        0xE068 => Code::BrowserStop,
        0xE069 => Code::BrowserForward,
        0xE06A => Code::BrowserBack,
        0xE06B => Code::LaunchApp1,
        0xE06C => Code::LaunchMail,
        0xE06D => Code::MediaSelect,

        _ => Code::Unidentified,
    }
}

/// One key location: the number W3C UI Events gives it and the codes of the
/// keys that sit there.
struct LocationRow {
    location: Location,
    /// `KeyboardEvent.location`'s `DOM_KEY_LOCATION_*`.
    #[cfg_attr(
        not(any(target_arch = "wasm32", test)),
        expect(dead_code, reason = "only the DOM reports a location by number")
    )]
    dom_number: u32,
    codes: &'static [Code],
}

/// Every key location. A number or a code no row names is `Standard`.
///
/// The one table of key locations: the DOM reports the number
/// (`location_of_number`); Win32 and AppKit report only the key, whose code
/// implies its place ([`location_for_code`]). The Android adapter
/// reads keyboard-types' own `Location`, whose variants the adapter matches
/// one by one, and `input::keys::mapping` holds them to the same rows.
const LOCATIONS: [LocationRow; 4] = [
    LocationRow {
        location: Location::Standard,
        dom_number: 0,
        codes: &[],
    },
    LocationRow {
        location: Location::Left,
        dom_number: 1,
        codes: &[
            Code::ShiftLeft,
            Code::ControlLeft,
            Code::AltLeft,
            Code::MetaLeft,
        ],
    },
    LocationRow {
        location: Location::Right,
        dom_number: 2,
        codes: &[
            Code::ShiftRight,
            Code::ControlRight,
            Code::AltRight,
            Code::MetaRight,
        ],
    },
    LocationRow {
        location: Location::Numpad,
        dom_number: 3,
        codes: &[
            Code::Numpad0,
            Code::Numpad1,
            Code::Numpad2,
            Code::Numpad3,
            Code::Numpad4,
            Code::Numpad5,
            Code::Numpad6,
            Code::Numpad7,
            Code::Numpad8,
            Code::Numpad9,
            Code::NumpadEnter,
            Code::NumpadAdd,
            Code::NumpadSubtract,
            Code::NumpadMultiply,
            Code::NumpadDivide,
            Code::NumpadDecimal,
            Code::NumpadComma,
            Code::NumpadEqual,
            Code::NumLock,
        ],
    },
];

/// The location the DOM numbers `number` (`KeyboardEvent.location`,
/// `DOM_KEY_LOCATION_*`). A number it does not define is `Standard`, not
/// dropped.
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn location_of_number(number: u32) -> Location {
    LOCATIONS
        .iter()
        .find(|row| row.dom_number == number)
        .map_or(Location::Standard, |row| row.location)
}

/// The W3C `location` a `code` implies: numpad keys report `Numpad`, sided
/// modifiers report their side, everything else is `Standard`. Win32 and
/// AppKit (via [`super::apple::keys`]) report no location, only the key, so
/// their location comes from its code by the same table that names the
/// location the DOM reports.
pub fn location_for_code(code: Code) -> Location {
    LOCATIONS
        .iter()
        .find(|row| row.codes.contains(&code))
        .map_or(Location::Standard, |row| row.location)
}

#[cfg(target_os = "android")]
pub(crate) mod adapter {
    //! The keyboard-only boundary for the audited Android mappings.
    //!
    //! Native key tables stay in their maintained ecosystem adapters. Their results
    //! are converted here into the owned FLUI contract; pointer input never passes
    //! through upstream event values.

    use flui_platform::input::keyboard::{Code, Location, Modifiers, NamedKey};
    use keyboard_types as upstream;

    pub(crate) fn modifiers(value: upstream::Modifiers) -> Modifiers {
        use upstream::Modifiers as Up;
        #[expect(deprecated, reason = "legacy modifier spellings normalize to Meta")]
        let pairs = [
            (Up::ALT, Modifiers::ALT),
            (Up::ALT_GRAPH, Modifiers::ALT_GRAPH),
            (Up::CAPS_LOCK, Modifiers::CAPS_LOCK),
            (Up::CONTROL, Modifiers::CONTROL),
            (Up::FN, Modifiers::FN),
            (Up::FN_LOCK, Modifiers::FN_LOCK),
            (Up::META, Modifiers::META),
            (Up::NUM_LOCK, Modifiers::NUM_LOCK),
            (Up::SCROLL_LOCK, Modifiers::SCROLL_LOCK),
            (Up::SHIFT, Modifiers::SHIFT),
            (Up::SYMBOL, Modifiers::SYMBOL),
            (Up::SYMBOL_LOCK, Modifiers::SYMBOL_LOCK),
            (Up::HYPER, Modifiers::META),
            (Up::SUPER, Modifiers::META),
        ];
        pairs
            .into_iter()
            .filter(|(from, _)| value.contains(*from))
            .fold(Modifiers::NONE, |set, (_, to)| set | to)
    }

    pub(crate) fn named_key(value: upstream::NamedKey) -> NamedKey {
        match value.to_string().as_str() {
            "Hyper" | "Super" => NamedKey::Meta,
            spelling => NamedKey::from_w3c(spelling).unwrap_or(NamedKey::Unidentified),
        }
    }

    pub(crate) fn code(value: upstream::Code) -> Code {
        Code::from_w3c(&value.to_string()).unwrap_or(Code::Unidentified)
    }

    /// keyboard-types' location, variant by variant: a variant keyboard-types
    /// adds does not compile until it is named here.
    pub(crate) fn location(value: upstream::Location) -> Location {
        match value {
            upstream::Location::Standard => Location::Standard,
            upstream::Location::Left => Location::Left,
            upstream::Location::Right => Location::Right,
            upstream::Location::Numpad => Location::Numpad,
        }
    }

    // The upstream key events are not FLUI's, so integration tests cannot
    // construct the complete native input. This private boundary is tested here;
    // native public producer coverage remains in the backend probes.
    #[cfg(test)]
    mod tests {
        use super::*;
        use std::str::FromStr;

        fn every_named_key_and_code_round_trips_through_keyboard_types() {
            for key in NamedKey::ALL {
                let upstream = upstream::NamedKey::from_str(key.as_str())
                    .unwrap_or_else(|_| panic!("keyboard-types lacks {key:?}"));
                assert_eq!(named_key(upstream), *key);
            }
            for physical in Code::ALL {
                let upstream = upstream::Code::from_str(physical.as_str())
                    .unwrap_or_else(|_| panic!("keyboard-types lacks {physical:?}"));
                assert_eq!(code(upstream), *physical);
            }
        }

        #[expect(deprecated, reason = "the legacy names are what is under test")]
        fn legacy_meta_names_are_meta() {
            assert_eq!(named_key(upstream::NamedKey::Hyper), NamedKey::Meta);
            assert_eq!(named_key(upstream::NamedKey::Super), NamedKey::Meta);
            assert_eq!(
                modifiers(upstream::Modifiers::SUPER | upstream::Modifiers::CONTROL),
                Modifiers::META | Modifiers::CONTROL
            );
        }

        #[test]
        fn keyboard_adapter_contract() {
            crate::table_test::run_table(
                "keyboard_adapter_contract",
                &[
                    (
                        "every_named_key_and_code_round_trips_through_keyboard_types",
                        every_named_key_and_code_round_trips_through_keyboard_types,
                    ),
                    ("legacy_meta_names_are_meta", legacy_meta_names_are_meta),
                ],
            );
        }
    }
}

/// The table of the one location rule, which every backend's reading of a
/// key is held to: one physical key, as each backend reports it, sits at the
/// row's location.
#[cfg(test)]
mod mapping {
    use flui_platform::input::keyboard::{Code, Location};

    use super::{location_for_code, location_of_number, scancode_to_code};
    use crate::input::apple::keys::{keycode_to_code, kvk};
    use crate::input::windows::keys::CHARACTER_WITHOUT_A_KEY;

    /// One physical key as each backend reports it.
    struct Key {
        case: &'static str,
        /// Win32's scancode and whether it is extended.
        win32: (u16, bool),
        /// AppKit's virtual key code.
        appkit: u16,
        /// The number the DOM and Android report for its location.
        number: u32,
        location: Location,
    }

    const KEYS: [Key; 7] = [
        Key {
            case: "the A key",
            win32: (0x1E, false),
            appkit: kvk::ANSI_A,
            number: 0,
            location: Location::Standard,
        },
        Key {
            case: "the left Shift",
            win32: (0x2A, false),
            appkit: kvk::SHIFT,
            number: 1,
            location: Location::Left,
        },
        Key {
            case: "the right Shift",
            win32: (0x36, false),
            appkit: kvk::RIGHT_SHIFT,
            number: 2,
            location: Location::Right,
        },
        Key {
            case: "the left Meta",
            win32: (0x5B, true),
            appkit: kvk::COMMAND,
            number: 1,
            location: Location::Left,
        },
        Key {
            case: "the right Meta",
            win32: (0x5C, true),
            appkit: kvk::RIGHT_COMMAND,
            number: 2,
            location: Location::Right,
        },
        Key {
            case: "keypad 0",
            win32: (0x52, false),
            appkit: kvk::ANSI_KEYPAD_0,
            number: 3,
            location: Location::Numpad,
        },
        Key {
            case: "keypad Enter",
            win32: (0x1C, true),
            appkit: kvk::ANSI_KEYPAD_ENTER,
            number: 3,
            location: Location::Numpad,
        },
    ];

    /// What the keyboard-types adapter of the Android host reads
    /// for a key whose location keyboard-types numbers `number`.
    #[cfg(target_os = "android")]
    fn keyboard_types(number: u32) -> Location {
        use keyboard_types as upstream;

        let location = [
            upstream::Location::Standard,
            upstream::Location::Left,
            upstream::Location::Right,
            upstream::Location::Numpad,
        ]
        .into_iter()
        .find(|location| *location as u32 == number)
        .expect("BUG: a row numbers a location keyboard-types names");
        super::adapter::location(location)
    }

    #[test]
    fn every_backend_reads_a_key_at_one_location() {
        for key in KEYS {
            let case = key.case;
            let (scancode, extended) = key.win32;
            let code = scancode_to_code(scancode, extended);
            assert_eq!(location_for_code(code), key.location, "Win32: {case}");
            assert_eq!(
                location_for_code(keycode_to_code(key.appkit)),
                key.location,
                "AppKit: {case}"
            );
            assert_eq!(location_of_number(key.number), key.location, "DOM: {case}");
            #[cfg(target_os = "android")]
            assert_eq!(keyboard_types(key.number), key.location, "Android: {case}");
        }
        // A location the DOM may number later, and a character no key typed
        // (Win32's Alt+numpad text), are where every other key is.
        assert_eq!(location_of_number(4), Location::Standard);
        assert_eq!(
            location_for_code(Code::Unidentified),
            CHARACTER_WITHOUT_A_KEY
        );
    }
}
