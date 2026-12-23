//! The key rules every backend shares: the one table of key locations
//! (`location_of_number`, [`location_for_code`]), the character a held key was
//! pressed as (`PressedAs`) and the adapter from `keyboard-types` the Android
//! host reads its keys through. Which key a system's number names is
//! [`super::physical_keys`].
//!
//! What one platform alone says about a key is in that platform's own `keys`
//! module: [`super::windows::keys`], [`super::apple::keys`],
//! [`super::android::keys`] and [`super::web::keys`].
//!
//! The table has no `cfg` gate and names no platform type, so it compiles and
//! its tests run on every host.

use flui_platform::input::keyboard::{Code, Location};

#[cfg(any(native_loop, test))]
mod pressed_as;
#[cfg(native_loop)]
pub(crate) use pressed_as::PressedAs;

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
/// (`location_of_number`); every other host reports only the key, whose code
/// implies its place ([`location_for_code`]).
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
            Code::NumpadParenLeft,
            Code::NumpadParenRight,
            Code::NumpadBackspace,
            Code::NumpadClear,
            Code::NumpadClearEntry,
            Code::NumpadMemoryAdd,
            Code::NumpadMemoryClear,
            Code::NumpadMemoryRecall,
            Code::NumpadMemoryStore,
            Code::NumpadMemorySubtract,
            Code::NumpadHash,
            Code::NumpadStar,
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
/// modifiers report their side, everything else is `Standard`. Every host but
/// the Web reports no location, only the key, so its location comes from its
/// code by the same table that names the location the DOM reports.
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

    use flui_platform::input::keyboard::{Code, Modifiers, NamedKey};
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

    use super::{location_for_code, location_of_number};
    use crate::input::physical_keys::{MacKeyboard, code_of_mac_key, code_of_scan_code};
    use crate::input::windows::keys::CHARACTER_WITHOUT_A_KEY;

    /// One physical key as each backend reports it.
    struct Key {
        case: &'static str,
        /// Win32's scancode and whether it is extended.
        win32: (u16, bool),
        /// AppKit's virtual key code.
        appkit: u16,
        /// The number the DOM reports for its location.
        number: u32,
        location: Location,
    }

    const KEYS: [Key; 7] = [
        Key {
            case: "the A key",
            win32: (0x1E, false),
            appkit: 0x00,
            number: 0,
            location: Location::Standard,
        },
        Key {
            case: "the left Shift",
            win32: (0x2A, false),
            appkit: 0x38,
            number: 1,
            location: Location::Left,
        },
        Key {
            case: "the right Shift",
            win32: (0x36, false),
            appkit: 0x3C,
            number: 2,
            location: Location::Right,
        },
        Key {
            case: "the left Meta",
            win32: (0x5B, true),
            appkit: 0x37,
            number: 1,
            location: Location::Left,
        },
        Key {
            case: "the right Meta",
            win32: (0x5C, true),
            appkit: 0x36,
            number: 2,
            location: Location::Right,
        },
        Key {
            case: "keypad 0",
            win32: (0x52, false),
            appkit: 0x52,
            number: 3,
            location: Location::Numpad,
        },
        Key {
            case: "keypad Enter",
            win32: (0x1C, true),
            appkit: 0x4C,
            number: 3,
            location: Location::Numpad,
        },
    ];

    #[test]
    fn every_backend_reads_a_key_at_one_location() {
        for key in KEYS {
            let case = key.case;
            let (scancode, extended) = key.win32;
            let code = code_of_scan_code(scancode, extended);
            assert_eq!(location_for_code(code), key.location, "Win32: {case}");
            assert_eq!(
                location_for_code(code_of_mac_key(key.appkit, MacKeyboard::Other)),
                key.location,
                "AppKit: {case}"
            );
            assert_eq!(location_of_number(key.number), key.location, "DOM: {case}");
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
