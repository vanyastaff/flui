//! The physical key of an AppKit key event: its virtual key code, read by the
//! shape of the keyboard it was pressed on.

use flui_platform::input::keyboard::Code;
use objc2_app_kit::NSEvent;

use crate::input::physical_keys::{MacKeyboard, code_of_mac_key};

// HIToolbox's keyboard types; the Carbon umbrella framework exports both.
#[expect(
    unsafe_code,
    reason = "declares two functions of the system that no crate binds"
)]
#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    /// The type of the keyboard the last key event of the process came from.
    /// It takes nothing and answers a number at any time.
    safe fn LMGetKbdType() -> u8;
    /// The physical layout of the keyboards of a type, as a four-character
    /// code; one it does not know has the code `????`.
    safe fn KBGetLayoutType(keyboard_type: i16) -> u32;
}

/// `kKeyboardISO`.
const ISO: u32 = u32::from_be_bytes(*b"ISO ");

/// The physical key of `event`, a key event being delivered.
pub(crate) fn physical_key(event: &NSEvent) -> Code {
    let keyboard = if KBGetLayoutType(i16::from(LMGetKbdType())) == ISO {
        MacKeyboard::Iso
    } else {
        MacKeyboard::Other
    };
    code_of_mac_key(event.keyCode(), keyboard)
}
