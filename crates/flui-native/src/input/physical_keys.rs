//! The one table of physical keys: a key's W3C `code` beside the number each
//! system gives it, and the lookups the hosts read it by.
//!
//! Each row states all four numbers, or that the system has none, so a key is
//! added for every host at once. Each column is turned into an array indexed
//! by the number while the crate compiles, and a number two rows claim does
//! not compile.
//!
//! The columns are:
//!
//! - the usage on the USB HID keyboard page (0x07), which `UIKey.keyCode`
//!   gives on iOS;
//! - the kernel's evdev code (`linux/input-event-codes.h`), which Wayland
//!   sends, X11 sends eight higher, and Android gives as an event's scan code;
//! - the PC keyboard's set-1 make code, `0xE0xx` for an extended one, which
//!   Windows sends;
//! - the virtual key code of macOS (`kVK_*` in Carbon's `HIToolbox/Events.h`)
//!   on every keyboard but an ISO one, where two of them change places
//!   ([`MacKeyboard`]).
//!
//! The first 83 evdev codes are the set-1 codes, but for 69 (`KEY_NUMLOCK`):
//! Windows reports Num Lock as extended and gives 0x45 to Pause.
//!
//! A code is the W3C registry's (<https://www.w3.org/TR/uievents-code/>), or
//! where that has none for a key a system numbers, the one Chromium names it by.
//! The numbers are those Chromium (`dom_code_data.inc`) and Firefox
//! (`NativeKeyToDOMCodeName.h`) give the keys. Where the two differ, on macOS
//! 0x72, the table takes Chromium's `Insert` over Firefox's `Help`: that is
//! where a PC keyboard has it.

#![forbid(unsafe_code)]

use flui_platform::input::keyboard::Code;

/// In a row, that the system has no number for the key.
const NO: u16 = u16::MAX;

/// One physical key and its number on each system.
struct PhysicalKey {
    code: Code,
    /// The usage on the USB HID keyboard page.
    hid: u16,
    evdev: u16,
    /// The set-1 make code, `0xE0xx` for an extended one.
    scan: u16,
    /// The virtual key code of macOS.
    mac: u16,
}

/// A row: the key, then its HID usage, evdev code, scan code and macOS code.
const fn key(code: Code, hid: u16, evdev: u16, scan: u16, mac: u16) -> PhysicalKey {
    PhysicalKey {
        code,
        hid,
        evdev,
        scan,
        mac,
    }
}

/// Every physical key a host can name. A key a system numbers twice has a
/// further row for the other number.
const KEYS: &[PhysicalKey] = &[
    // The writing keys.
    key(Code::Backquote, 0x35, 41, 0x29, 0x32),
    key(Code::Digit1, 0x1E, 2, 0x02, 0x12),
    key(Code::Digit2, 0x1F, 3, 0x03, 0x13),
    key(Code::Digit3, 0x20, 4, 0x04, 0x14),
    key(Code::Digit4, 0x21, 5, 0x05, 0x15),
    key(Code::Digit5, 0x22, 6, 0x06, 0x17),
    key(Code::Digit6, 0x23, 7, 0x07, 0x16),
    key(Code::Digit7, 0x24, 8, 0x08, 0x1A),
    key(Code::Digit8, 0x25, 9, 0x09, 0x1C),
    key(Code::Digit9, 0x26, 10, 0x0A, 0x19),
    key(Code::Digit0, 0x27, 11, 0x0B, 0x1D),
    key(Code::Minus, 0x2D, 12, 0x0C, 0x1B),
    key(Code::Equal, 0x2E, 13, 0x0D, 0x18),
    key(Code::KeyA, 0x04, 30, 0x1E, 0x00),
    key(Code::KeyB, 0x05, 48, 0x30, 0x0B),
    key(Code::KeyC, 0x06, 46, 0x2E, 0x08),
    key(Code::KeyD, 0x07, 32, 0x20, 0x02),
    key(Code::KeyE, 0x08, 18, 0x12, 0x0E),
    key(Code::KeyF, 0x09, 33, 0x21, 0x03),
    key(Code::KeyG, 0x0A, 34, 0x22, 0x05),
    key(Code::KeyH, 0x0B, 35, 0x23, 0x04),
    key(Code::KeyI, 0x0C, 23, 0x17, 0x22),
    key(Code::KeyJ, 0x0D, 36, 0x24, 0x26),
    key(Code::KeyK, 0x0E, 37, 0x25, 0x28),
    key(Code::KeyL, 0x0F, 38, 0x26, 0x25),
    key(Code::KeyM, 0x10, 50, 0x32, 0x2E),
    key(Code::KeyN, 0x11, 49, 0x31, 0x2D),
    key(Code::KeyO, 0x12, 24, 0x18, 0x1F),
    key(Code::KeyP, 0x13, 25, 0x19, 0x23),
    key(Code::KeyQ, 0x14, 16, 0x10, 0x0C),
    key(Code::KeyR, 0x15, 19, 0x13, 0x0F),
    key(Code::KeyS, 0x16, 31, 0x1F, 0x01),
    key(Code::KeyT, 0x17, 20, 0x14, 0x11),
    key(Code::KeyU, 0x18, 22, 0x16, 0x20),
    key(Code::KeyV, 0x19, 47, 0x2F, 0x09),
    key(Code::KeyW, 0x1A, 17, 0x11, 0x0D),
    key(Code::KeyX, 0x1B, 45, 0x2D, 0x07),
    key(Code::KeyY, 0x1C, 21, 0x15, 0x10),
    key(Code::KeyZ, 0x1D, 44, 0x2C, 0x06),
    key(Code::BracketLeft, 0x2F, 26, 0x1A, 0x21),
    key(Code::BracketRight, 0x30, 27, 0x1B, 0x1E),
    key(Code::Backslash, 0x31, 43, 0x2B, 0x2A),
    key(Code::Semicolon, 0x33, 39, 0x27, 0x29),
    key(Code::Quote, 0x34, 40, 0x28, 0x27),
    key(Code::Comma, 0x36, 51, 0x33, 0x2B),
    key(Code::Period, 0x37, 52, 0x34, 0x2F),
    key(Code::Slash, 0x38, 53, 0x35, 0x2C),
    key(Code::IntlBackslash, 0x64, 86, 0x56, 0x0A),
    key(Code::IntlRo, 0x87, 89, 0x73, 0x5E),
    key(Code::IntlYen, 0x89, 124, 0x7D, 0x5D),
    // The keys around them.
    key(Code::Backspace, 0x2A, 14, 0x0E, 0x33),
    key(Code::Tab, 0x2B, 15, 0x0F, 0x30),
    key(Code::Enter, 0x28, 28, 0x1C, 0x24),
    key(Code::Space, 0x2C, 57, 0x39, 0x31),
    key(Code::CapsLock, 0x39, 58, 0x3A, 0x39),
    key(Code::ShiftLeft, 0xE1, 42, 0x2A, 0x38),
    key(Code::ShiftRight, 0xE5, 54, 0x36, 0x3C),
    key(Code::ControlLeft, 0xE0, 29, 0x1D, 0x3B),
    key(Code::ControlRight, 0xE4, 97, 0xE01D, 0x3E),
    key(Code::AltLeft, 0xE2, 56, 0x38, 0x3A),
    key(Code::AltRight, 0xE6, 100, 0xE038, 0x3D),
    key(Code::MetaLeft, 0xE3, 125, 0xE05B, 0x37),
    key(Code::MetaRight, 0xE7, 126, 0xE05C, 0x36),
    key(Code::ContextMenu, 0x65, 127, 0xE05D, 0x6E),
    key(Code::Fn, NO, 464, NO, 0x3F),
    // The keys of Japanese and Korean keyboards.
    key(Code::KanaMode, 0x88, 93, 0x70, NO),
    key(Code::Convert, 0x8A, 92, 0x79, NO),
    key(Code::NonConvert, 0x8B, 94, 0x7B, NO),
    key(Code::Lang1, 0x90, 122, 0x72, 0x68),
    key(Code::Lang2, 0x91, 123, 0x71, 0x66),
    key(Code::Lang3, 0x92, 90, 0x78, NO),
    key(Code::Lang4, 0x93, 91, 0x77, NO),
    key(Code::Lang5, 0x94, 85, NO, NO),
    // The control pad and the arrows.
    key(Code::Insert, 0x49, 110, 0xE052, 0x72),
    key(Code::Delete, 0x4C, 111, 0xE053, 0x75),
    key(Code::Home, 0x4A, 102, 0xE047, 0x73),
    key(Code::End, 0x4D, 107, 0xE04F, 0x77),
    key(Code::PageUp, 0x4B, 104, 0xE049, 0x74),
    key(Code::PageDown, 0x4E, 109, 0xE051, 0x79),
    key(Code::ArrowUp, 0x52, 103, 0xE048, 0x7E),
    key(Code::ArrowDown, 0x51, 108, 0xE050, 0x7D),
    key(Code::ArrowLeft, 0x50, 105, 0xE04B, 0x7B),
    key(Code::ArrowRight, 0x4F, 106, 0xE04D, 0x7C),
    // The function row.
    key(Code::Escape, 0x29, 1, 0x01, 0x35),
    key(Code::F1, 0x3A, 59, 0x3B, 0x7A),
    key(Code::F2, 0x3B, 60, 0x3C, 0x78),
    key(Code::F3, 0x3C, 61, 0x3D, 0x63),
    key(Code::F4, 0x3D, 62, 0x3E, 0x76),
    key(Code::F5, 0x3E, 63, 0x3F, 0x60),
    key(Code::F6, 0x3F, 64, 0x40, 0x61),
    key(Code::F7, 0x40, 65, 0x41, 0x62),
    key(Code::F8, 0x41, 66, 0x42, 0x64),
    key(Code::F9, 0x42, 67, 0x43, 0x65),
    key(Code::F10, 0x43, 68, 0x44, 0x6D),
    key(Code::F11, 0x44, 87, 0x57, 0x67),
    key(Code::F12, 0x45, 88, 0x58, 0x6F),
    key(Code::F13, 0x68, 183, 0x64, 0x69),
    key(Code::F14, 0x69, 184, 0x65, 0x6B),
    key(Code::F15, 0x6A, 185, 0x66, 0x71),
    key(Code::F16, 0x6B, 186, 0x67, 0x6A),
    key(Code::F17, 0x6C, 187, 0x68, 0x40),
    key(Code::F18, 0x6D, 188, 0x69, 0x4F),
    key(Code::F19, 0x6E, 189, 0x6A, 0x50),
    key(Code::F20, 0x6F, 190, 0x6B, 0x5A),
    key(Code::F21, 0x70, 191, 0x6C, NO),
    key(Code::F22, 0x71, 192, 0x6D, NO),
    key(Code::F23, 0x72, 193, 0x6E, NO),
    key(Code::F24, 0x73, 194, 0x76, NO),
    key(Code::PrintScreen, 0x46, 99, 0xE037, NO),
    key(Code::ScrollLock, 0x47, 70, 0x46, NO),
    key(Code::Pause, 0x48, 119, 0x45, NO),
    // The keypad.
    key(Code::NumLock, 0x53, 69, 0xE045, 0x47),
    key(Code::Numpad0, 0x62, 82, 0x52, 0x52),
    key(Code::Numpad1, 0x59, 79, 0x4F, 0x53),
    key(Code::Numpad2, 0x5A, 80, 0x50, 0x54),
    key(Code::Numpad3, 0x5B, 81, 0x51, 0x55),
    key(Code::Numpad4, 0x5C, 75, 0x4B, 0x56),
    key(Code::Numpad5, 0x5D, 76, 0x4C, 0x57),
    key(Code::Numpad6, 0x5E, 77, 0x4D, 0x58),
    key(Code::Numpad7, 0x5F, 71, 0x47, 0x59),
    key(Code::Numpad8, 0x60, 72, 0x48, 0x5B),
    key(Code::Numpad9, 0x61, 73, 0x49, 0x5C),
    key(Code::NumpadAdd, 0x57, 78, 0x4E, 0x45),
    key(Code::NumpadSubtract, 0x56, 74, 0x4A, 0x4E),
    key(Code::NumpadMultiply, 0x55, 55, 0x37, 0x43),
    key(Code::NumpadDivide, 0x54, 98, 0xE035, 0x4B),
    key(Code::NumpadDecimal, 0x63, 83, 0x53, 0x41),
    key(Code::NumpadEnter, 0x58, 96, 0xE01C, 0x4C),
    key(Code::NumpadEqual, 0x67, 117, 0x59, 0x51),
    key(Code::NumpadComma, 0x85, 121, 0x7E, 0x5F),
    key(Code::NumpadParenLeft, 0xB6, 179, NO, NO),
    key(Code::NumpadParenRight, 0xB7, 180, NO, NO),
    key(Code::NumpadBackspace, 0xBB, NO, NO, NO),
    key(Code::NumpadMemoryStore, 0xD0, NO, NO, NO),
    key(Code::NumpadMemoryRecall, 0xD1, NO, NO, NO),
    key(Code::NumpadMemoryClear, 0xD2, NO, NO, NO),
    key(Code::NumpadMemoryAdd, 0xD3, NO, NO, NO),
    key(Code::NumpadMemorySubtract, 0xD4, NO, NO, NO),
    key(Code::NumpadClear, 0xD8, NO, NO, NO),
    key(Code::NumpadClearEntry, 0xD9, NO, NO, NO),
    // The editing keys of workstation keyboards.
    key(Code::Again, 0x79, 129, NO, NO),
    key(Code::Undo, 0x7A, 131, 0xE008, NO),
    key(Code::Cut, 0x7B, 137, 0xE017, NO),
    key(Code::Copy, 0x7C, 133, 0xE018, NO),
    key(Code::Paste, 0x7D, 135, 0xE00A, NO),
    key(Code::Find, 0x7E, 136, NO, NO),
    key(Code::Open, 0x74, 134, NO, NO),
    key(Code::Props, 0xA3, 130, NO, NO),
    key(Code::Select, 0x77, 132, NO, NO),
    key(Code::Help, 0x75, 138, 0xE03B, NO),
    key(Code::Abort, 0x9B, NO, NO, NO),
    // Power, sound and brightness.
    key(Code::Power, 0x66, 116, 0xE05E, NO),
    key(Code::Sleep, NO, 142, 0xE05F, NO),
    key(Code::WakeUp, NO, 143, 0xE063, NO),
    key(Code::Eject, NO, 161, 0xE02C, NO),
    key(Code::AudioVolumeMute, 0x7F, 113, 0xE020, 0x4A),
    key(Code::AudioVolumeDown, 0x81, 114, 0xE02E, 0x49),
    key(Code::AudioVolumeUp, 0x80, 115, 0xE030, 0x48),
    key(Code::BrightnessDown, NO, 224, NO, NO),
    key(Code::BrightnessUp, NO, 225, NO, NO),
    key(Code::DisplayToggleIntExt, NO, 227, NO, NO),
    key(Code::ZoomToggle, NO, 372, NO, NO),
    key(Code::KeyboardLayoutSelect, NO, 584, NO, NO),
    key(Code::KeyboardBacklightToggle, NO, 228, NO, NO),
    key(Code::MicrophoneMuteToggle, NO, 248, NO, NO),
    key(Code::PrivacyScreenToggle, NO, 0x279, NO, NO),
    // Media.
    key(Code::MediaPlayPause, NO, 164, 0xE022, NO),
    key(Code::MediaPlay, NO, 207, NO, NO),
    key(Code::MediaPause, NO, 201, NO, NO),
    key(Code::MediaStop, NO, 166, 0xE024, NO),
    key(Code::MediaTrackNext, NO, 163, 0xE019, NO),
    key(Code::MediaTrackPrevious, NO, 165, 0xE010, NO),
    key(Code::MediaFastForward, NO, 208, NO, NO),
    key(Code::MediaRewind, NO, 168, NO, NO),
    key(Code::MediaRecord, NO, 167, NO, NO),
    key(Code::MediaSelect, NO, 226, 0xE06D, NO),
    // Browsers, mail and applications.
    key(Code::BrowserBack, NO, 158, 0xE06A, NO),
    key(Code::BrowserForward, NO, 159, 0xE069, NO),
    key(Code::BrowserRefresh, NO, 173, 0xE067, NO),
    key(Code::BrowserStop, NO, 128, 0xE068, NO),
    key(Code::BrowserSearch, NO, 217, 0xE065, NO),
    key(Code::BrowserFavorites, NO, 156, 0xE066, NO),
    key(Code::BrowserHome, NO, 172, 0xE032, NO),
    key(Code::LaunchMail, NO, 155, 0xE06C, NO),
    key(Code::MailReply, NO, 232, NO, NO),
    key(Code::MailForward, NO, 233, NO, NO),
    key(Code::MailSend, NO, 231, NO, NO),
    key(Code::LaunchApp1, NO, 157, 0xE06B, NO),
    key(Code::LaunchApp2, NO, 140, 0xE021, NO),
    key(Code::LaunchAssistant, NO, 583, NO, NO),
    key(Code::LaunchControlPanel, NO, 579, NO, NO),
    key(Code::LaunchScreenSaver, NO, 581, NO, NO),
    key(Code::SelectTask, NO, 580, NO, NO),
    key(Code::ShowAllWindows, NO, 120, NO, NO),
    // The second number of a key above.
    // The key beside Enter on an ISO keyboard, which USB numbers apart.
    key(Code::Backslash, 0x32, NO, NO, NO),
    // Pause while Control is held (Break), and Print Screen while Alt is (SysRq).
    key(Code::Pause, NO, NO, 0xE046, NO),
    key(Code::PrintScreen, NO, NO, 0x54, NO),
    // 한/영 and 한자 of a Korean keyboard, whose scan codes have the high bit a
    // break code has. The layout says whether they come as extended.
    key(Code::Lang1, NO, NO, 0xF2, NO),
    key(Code::Lang1, NO, NO, 0xE0F2, NO),
    key(Code::Lang2, NO, NO, 0xF1, NO),
    key(Code::Lang2, NO, NO, 0xE0F1, NO),
    // The keypad comma of a PC-98 keyboard.
    key(Code::NumpadComma, 0x8C, 95, 0x5C, NO),
    // "My Computer" and the media player: the numbers above are those the kernel
    // gives a PC keyboard's keys, these the ones it gives USB's.
    key(Code::LaunchApp1, NO, 144, NO, NO),
    key(Code::MediaSelect, NO, 171, NO, NO),
];

/// A column of [`KEYS`].
#[derive(Clone, Copy)]
enum Column {
    Hid,
    Evdev,
    Scan,
    Mac,
}

/// The keys of `column` by their number.
const fn by_number<const N: usize>(column: Column) -> [Code; N] {
    let mut codes = [Code::Unidentified; N];
    let mut row = 0;
    while row < KEYS.len() {
        let key = &KEYS[row];
        let number = match column {
            Column::Hid => key.hid,
            Column::Evdev => key.evdev,
            Column::Scan => key.scan,
            Column::Mac => key.mac,
        };
        if number != NO {
            let index = match column {
                Column::Scan => scan_index(number & 0xFF, number & 0xFF00 == 0xE000),
                Column::Hid | Column::Evdev | Column::Mac => number as usize,
            };
            assert!(
                matches!(codes[index], Code::Unidentified),
                "two rows give one number to a key"
            );
            codes[index] = key.code;
        }
        row += 1;
    }
    codes
}

/// How many scan codes there are, extended or not: a byte of each.
const SCAN_CODES: usize = 0x100;

/// Where a scan code stands in [`SCAN`]: the extended ones follow the others.
const fn scan_index(scan_code: u16, extended: bool) -> usize {
    scan_code as usize + if extended { SCAN_CODES } else { 0 }
}

static HID: [Code; 0x100] = by_number(Column::Hid);
static EVDEV: [Code; 0x280] = by_number(Column::Evdev);
static SCAN: [Code; 2 * SCAN_CODES] = by_number(Column::Scan);
static MAC: [Code; 0x80] = by_number(Column::Mac);

/// The key at `index` of a column, `Unidentified` where no row has the number.
fn at(column: &[Code], index: usize) -> Code {
    column.get(index).copied().unwrap_or(Code::Unidentified)
}

/// The key USB numbers `usage` on its keyboard page, as `UIKey.keyCode` gives
/// it.
#[must_use]
pub fn code_of_hid_usage(usage: isize) -> Code {
    usize::try_from(usage).map_or(Code::Unidentified, |usage| at(&HID, usage))
}

/// The key the kernel's evdev code `code` names.
#[must_use]
pub fn code_of_evdev(code: u32) -> Code {
    usize::try_from(code).map_or(Code::Unidentified, |code| at(&EVDEV, code))
}

/// The key whose set-1 make code is `scan_code`, with the prefix `0xE0` where
/// `extended`: the two halves a Windows key message carries in its `lParam`.
#[must_use]
pub fn code_of_scan_code(scan_code: u16, extended: bool) -> Code {
    if usize::from(scan_code) < SCAN_CODES {
        at(&SCAN, scan_index(scan_code, extended))
    } else {
        Code::Unidentified
    }
}

/// The physical layout of an Apple keyboard, as macOS tells it of the one a key
/// event is of (`KBGetLayoutType`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a keyboard has the ISO shape or it has not"
)]
pub enum MacKeyboard {
    /// A European one, with one key more, beside the left Shift.
    Iso,
    /// An American or a Japanese one, or one macOS does not know.
    Other,
}

/// The key macOS gives the virtual key code `key_code` (`NSEvent.keyCode`) on
/// `keyboard`.
///
/// On an ISO keyboard macOS gives the key beside the left Shift the number an
/// American one has beside 1, and the key beside 1 the number of the key more:
/// the two change places.
#[must_use]
pub fn code_of_mac_key(key_code: u16, keyboard: MacKeyboard) -> Code {
    match (keyboard, at(&MAC, usize::from(key_code))) {
        (MacKeyboard::Iso, Code::Backquote) => Code::IntlBackslash,
        (MacKeyboard::Iso, Code::IntlBackslash) => Code::Backquote,
        (MacKeyboard::Iso | MacKeyboard::Other, code) => code,
    }
}

#[cfg(test)]
mod tests {
    use flui_platform::input::keyboard::Location;

    use super::*;
    use crate::input::keys::location_for_code;

    /// A key is the same key on every system: one row, read by the number of
    /// each.
    #[test]
    fn a_key_is_named_alike_by_every_system() {
        // (the key, its HID usage, evdev code, scan code, whether extended,
        // and macOS code)
        let table = [
            (Code::KeyA, 0x04, 30, (0x1E, false), 0x00),
            (Code::KeyZ, 0x1D, 44, (0x2C, false), 0x06),
            (Code::Digit1, 0x1E, 2, (0x02, false), 0x12),
            (Code::Digit0, 0x27, 11, (0x0B, false), 0x1D),
            (Code::Escape, 0x29, 1, (0x01, false), 0x35),
            (Code::Backspace, 0x2A, 14, (0x0E, false), 0x33),
            (Code::Delete, 0x4C, 111, (0x53, true), 0x75),
            (Code::MetaLeft, 0xE3, 125, (0x5B, true), 0x37),
            (Code::MetaRight, 0xE7, 126, (0x5C, true), 0x36),
            (Code::F12, 0x45, 88, (0x58, false), 0x6F),
            (Code::Digit6, 0x23, 7, (0x07, false), 0x16),
            (Code::Enter, 0x28, 28, (0x1C, false), 0x24),
            (Code::NumpadEnter, 0x58, 96, (0x1C, true), 0x4C),
            (Code::NumLock, 0x53, 69, (0x45, true), 0x47),
            (Code::ArrowUp, 0x52, 103, (0x48, true), 0x7E),
            (Code::Numpad8, 0x60, 72, (0x48, false), 0x5B),
            (Code::IntlBackslash, 0x64, 86, (0x56, false), 0x0A),
            (Code::AltRight, 0xE6, 100, (0x38, true), 0x3D),
            (Code::Lang1, 0x90, 122, (0x72, false), 0x68),
            (Code::F20, 0x6F, 190, (0x6B, false), 0x5A),
        ];
        for (code, usage, evdev, (scan_code, extended), mac) in table {
            assert_eq!(code_of_hid_usage(usage), code, "HID {usage:#x}");
            assert_eq!(code_of_evdev(evdev), code, "evdev {evdev}");
            assert_eq!(
                code_of_scan_code(scan_code, extended),
                code,
                "scan code {scan_code:#x}, extended: {extended}"
            );
            assert_eq!(
                code_of_mac_key(mac, MacKeyboard::Other),
                code,
                "macOS {mac:#x}"
            );
        }
    }

    /// The numbers of a column, stated a second time in the order its system
    /// lists them: a number that names another key fails here.
    fn assert_numbers(system: &str, code_of: impl Fn(u32) -> Code, runs: &[(u32, &str)]) {
        let mut stated = Vec::new();
        for (first, keys) in runs {
            for (number, key) in (*first..).zip(keys.split_whitespace()) {
                // A number the system gives no key a host can name.
                if key != "-" {
                    assert_eq!(code_of(number).as_str(), key, "{system} {number:#x}");
                    stated.push(number);
                }
            }
        }
        let named: Vec<u32> = (0..0x300)
            .filter(|&number| code_of(number) != Code::Unidentified)
            .collect();
        stated.sort_unstable();
        assert_eq!(named, stated, "{system}: the numbers a key has");
    }

    /// The keyboard page of the USB HID usage tables (0x07).
    #[test]
    fn a_hid_usage_names_its_physical_key() {
        assert_numbers(
            "HID",
            |usage| code_of_hid_usage(isize::try_from(usage).expect("a small number")),
            &[
                (
                    0x04,
                    "KeyA KeyB KeyC KeyD KeyE KeyF KeyG KeyH KeyI KeyJ KeyK KeyL KeyM",
                ),
                (
                    0x11,
                    "KeyN KeyO KeyP KeyQ KeyR KeyS KeyT KeyU KeyV KeyW KeyX KeyY KeyZ",
                ),
                (
                    0x1E,
                    "Digit1 Digit2 Digit3 Digit4 Digit5 Digit6 Digit7 Digit8 Digit9 Digit0",
                ),
                (
                    0x28,
                    "Enter Escape Backspace Tab Space Minus Equal BracketLeft BracketRight",
                ),
                (
                    0x31,
                    "Backslash Backslash Semicolon Quote Backquote Comma Period Slash CapsLock",
                ),
                (0x3A, "F1 F2 F3 F4 F5 F6 F7 F8 F9 F10 F11 F12"),
                (
                    0x46,
                    "PrintScreen ScrollLock Pause Insert Home PageUp Delete End PageDown",
                ),
                (0x4F, "ArrowRight ArrowLeft ArrowDown ArrowUp NumLock"),
                (
                    0x54,
                    "NumpadDivide NumpadMultiply NumpadSubtract NumpadAdd NumpadEnter",
                ),
                (
                    0x59,
                    "Numpad1 Numpad2 Numpad3 Numpad4 Numpad5 Numpad6 Numpad7 Numpad8 Numpad9",
                ),
                (
                    0x62,
                    "Numpad0 NumpadDecimal IntlBackslash ContextMenu Power NumpadEqual",
                ),
                (0x68, "F13 F14 F15 F16 F17 F18 F19 F20 F21 F22 F23 F24"),
                (0x74, "Open Help - Select - Again Undo Cut Copy Paste Find"),
                (
                    0x7F,
                    "AudioVolumeMute AudioVolumeUp AudioVolumeDown - - - NumpadComma",
                ),
                (
                    0x87,
                    "IntlRo KanaMode IntlYen Convert NonConvert NumpadComma",
                ),
                (0x90, "Lang1 Lang2 Lang3 Lang4 Lang5"),
                (0x9B, "Abort"),
                (0xA3, "Props"),
                (
                    0xB6,
                    "NumpadParenLeft NumpadParenRight - - - NumpadBackspace",
                ),
                (
                    0xD0,
                    "NumpadMemoryStore NumpadMemoryRecall NumpadMemoryClear NumpadMemoryAdd",
                ),
                (
                    0xD4,
                    "NumpadMemorySubtract - - - NumpadClear NumpadClearEntry",
                ),
                (0xE0, "ControlLeft ShiftLeft AltLeft MetaLeft"),
                (0xE4, "ControlRight ShiftRight AltRight MetaRight"),
            ],
        );
    }

    /// The first 83 evdev codes are a PC keyboard's scan codes, but for Num
    /// Lock.
    #[test]
    fn the_kernel_numbers_a_pc_keyboard_by_its_scan_codes() {
        for number in (1..=83).filter(|number| *number != 69) {
            assert_eq!(
                code_of_evdev(u32::from(number)),
                code_of_scan_code(number, false),
                "{number}"
            );
        }
    }

    /// The kernel's `input-event-codes.h`.
    #[test]
    fn an_evdev_code_names_its_physical_key() {
        assert_numbers(
            "evdev",
            code_of_evdev,
            &[
                (
                    1,
                    "Escape Digit1 Digit2 Digit3 Digit4 Digit5 Digit6 Digit7 Digit8 Digit9",
                ),
                (
                    11,
                    "Digit0 Minus Equal Backspace Tab KeyQ KeyW KeyE KeyR KeyT KeyY KeyU KeyI",
                ),
                (
                    24,
                    "KeyO KeyP BracketLeft BracketRight Enter ControlLeft KeyA KeyS KeyD KeyF",
                ),
                (
                    34,
                    "KeyG KeyH KeyJ KeyK KeyL Semicolon Quote Backquote ShiftLeft Backslash",
                ),
                (
                    44,
                    "KeyZ KeyX KeyC KeyV KeyB KeyN KeyM Comma Period Slash ShiftRight",
                ),
                (
                    55,
                    "NumpadMultiply AltLeft Space CapsLock F1 F2 F3 F4 F5 F6 F7 F8 F9 F10",
                ),
                (
                    69,
                    "NumLock ScrollLock Numpad7 Numpad8 Numpad9 NumpadSubtract Numpad4",
                ),
                (
                    76,
                    "Numpad5 Numpad6 NumpadAdd Numpad1 Numpad2 Numpad3 Numpad0 NumpadDecimal",
                ),
                (
                    85,
                    "Lang5 IntlBackslash F11 F12 IntlRo Lang3 Lang4 Convert KanaMode",
                ),
                (
                    94,
                    "NonConvert NumpadComma NumpadEnter ControlRight NumpadDivide PrintScreen",
                ),
                (
                    100,
                    "AltRight - Home ArrowUp PageUp ArrowLeft ArrowRight End ArrowDown",
                ),
                (
                    109,
                    "PageDown Insert Delete - AudioVolumeMute AudioVolumeDown AudioVolumeUp",
                ),
                (
                    116,
                    "Power NumpadEqual - Pause ShowAllWindows NumpadComma Lang1 Lang2 IntlYen",
                ),
                (
                    125,
                    "MetaLeft MetaRight ContextMenu BrowserStop Again Props Undo Select Copy",
                ),
                (
                    134,
                    "Open Paste Find Cut Help - LaunchApp2 - Sleep WakeUp LaunchApp1",
                ),
                (
                    155,
                    "LaunchMail BrowserFavorites LaunchApp1 BrowserBack BrowserForward",
                ),
                (
                    161,
                    "Eject - MediaTrackNext MediaPlayPause MediaTrackPrevious MediaStop",
                ),
                (
                    167,
                    "MediaRecord MediaRewind - - MediaSelect BrowserHome BrowserRefresh",
                ),
                (
                    179,
                    "NumpadParenLeft NumpadParenRight - - F13 F14 F15 F16 F17 F18 F19",
                ),
                (190, "F20 F21 F22 F23 F24"),
                (201, "MediaPause - - - - - MediaPlay MediaFastForward"),
                (
                    217,
                    "BrowserSearch - - - - - - BrightnessDown BrightnessUp MediaSelect",
                ),
                (
                    227,
                    "DisplayToggleIntExt KeyboardBacklightToggle - - MailSend MailReply",
                ),
                (233, "MailForward"),
                (248, "MicrophoneMuteToggle"),
                (0x174, "ZoomToggle"),
                (0x1D0, "Fn"),
                (
                    0x243,
                    "LaunchControlPanel SelectTask LaunchScreenSaver - LaunchAssistant",
                ),
                (0x248, "KeyboardLayoutSelect"),
                (0x279, "PrivacyScreenToggle"),
            ],
        );
    }

    /// An ISO keyboard's key beside 1 is `Backquote` and the one beside the
    /// left Shift `IntlBackslash`, though macOS numbers them the other way
    /// round; no other key changes place.
    #[test]
    fn an_iso_apple_keyboard_has_two_keys_in_each_others_place() {
        const SECTION: u16 = 0x0A;
        const GRAVE: u16 = 0x32;
        for (key_code, iso, other) in [
            (SECTION, Code::Backquote, Code::IntlBackslash),
            (GRAVE, Code::IntlBackslash, Code::Backquote),
        ] {
            assert_eq!(code_of_mac_key(key_code, MacKeyboard::Iso), iso);
            assert_eq!(code_of_mac_key(key_code, MacKeyboard::Other), other);
        }
        for key_code in (0..0x80).filter(|code| ![SECTION, GRAVE].contains(code)) {
            assert_eq!(
                code_of_mac_key(key_code, MacKeyboard::Iso),
                code_of_mac_key(key_code, MacKeyboard::Other),
                "{key_code:#x}"
            );
        }
    }

    /// The two keys beside Space of a Korean keyboard, whose scan codes look
    /// like break codes.
    #[test]
    fn a_korean_keyboard_names_its_language_keys() {
        for extended in [false, true] {
            assert_eq!(code_of_scan_code(0xF2, extended), Code::Lang1);
            assert_eq!(code_of_scan_code(0xF1, extended), Code::Lang2);
        }
    }

    /// Pause and Num Lock share the number 0x45: the kernel gives it to Num
    /// Lock, and Windows to Pause, with Num Lock extended.
    #[test]
    fn num_lock_is_not_pause() {
        assert_eq!(code_of_evdev(0x45), Code::NumLock);
        assert_eq!(code_of_evdev(119), Code::Pause);
        assert_eq!(code_of_scan_code(0x45, false), Code::Pause);
        assert_eq!(code_of_scan_code(0x45, true), Code::NumLock);
    }

    /// A key a system numbers twice is one key by either number.
    #[test]
    fn a_key_numbered_twice_is_one_key() {
        assert_eq!(code_of_hid_usage(0x31), Code::Backslash);
        assert_eq!(code_of_hid_usage(0x32), Code::Backslash);
        assert_eq!(code_of_scan_code(0x46, true), Code::Pause, "Control+Pause");
        assert_eq!(code_of_scan_code(0x37, true), Code::PrintScreen);
        assert_eq!(code_of_scan_code(0x54, false), Code::PrintScreen, "Alt");
        for evdev in [144, 157] {
            assert_eq!(code_of_evdev(evdev), Code::LaunchApp1, "evdev {evdev}");
        }
    }

    /// A number no row has is no key, past the end of a column included, and
    /// neither is a break code: 0x9C is the release of Enter, not keypad Enter.
    #[test]
    fn a_number_without_a_key_is_unidentified() {
        for usage in [isize::MIN, -1, 0, 3, 0xFF, 0x100, isize::MAX] {
            assert_eq!(code_of_hid_usage(usage), Code::Unidentified, "{usage}");
        }
        for code in [0, 84, 0x110, 0x27F, 0x280, u32::MAX] {
            assert_eq!(code_of_evdev(code), Code::Unidentified, "{code}");
        }
        for scan_code in [0, 0x55, 0x7F, 0x80, 0x9C, 0xE01C, u16::MAX] {
            assert_eq!(
                code_of_scan_code(scan_code, false),
                Code::Unidentified,
                "{scan_code:#x}"
            );
        }
        assert_eq!(code_of_scan_code(0x01, true), Code::Unidentified);
        assert_eq!(code_of_scan_code(0x81, true), Code::Unidentified);
        for key_code in [0x34, 0x7F, 0x80, u16::MAX] {
            for keyboard in [MacKeyboard::Iso, MacKeyboard::Other] {
                assert_eq!(code_of_mac_key(key_code, keyboard), Code::Unidentified);
            }
        }
    }

    /// Every keypad key of the table sits on the keypad.
    #[test]
    fn a_keypad_key_sits_on_the_keypad() {
        for key in KEYS {
            let named = key.code.as_str().starts_with("Numpad");
            assert_eq!(
                location_for_code(key.code) == Location::Numpad,
                named || key.code == Code::NumLock,
                "{:?}",
                key.code
            );
        }
    }
}
