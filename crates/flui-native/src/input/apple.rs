//! The Apple hosts' input: AppKit's events at the window's content view
//! (`macos`) and UIKit's touches and Pencil (`ios`), each copied into plain
//! readings for the pointer assembly.
//!
//! - [`keys`]: the AppKit keyboard tables; built on every target and public,
//!   hidden from the documentation, for the backend conformance table in
//!   `tests/`;
//! - `wheel`: AppKit's wheel step; pure, built for macOS and for tests on
//!   every host;
//! - `title_bar`: where a left press on a title bar the application draws
//!   goes, and what a double-click on it does; pure, built for macOS and for
//!   tests on every host;
//! - `macos`: each content view's input (the owner's content view is the
//!   responder its window's input arrives at), and the translation of its
//!   `NSEvent`s (`events`);
//! - `ios`: the translation of a view's `UITouch`es.

#[doc(hidden)]
pub mod keys {
    //! macOS (AppKit) keyboard translation decisions.
    //!
    //! Everything the AppKit backend decides about a keystroke from its virtual
    //! keycode — which W3C `code` names the physical key, and which named `Key`
    //! intercepts the `NSEvent.characters` text path — lives here as pure
    //! functions over the raw `NSEvent.keyCode` value.
    //!
    //! Like [`super::keys`] (the Win32 twin this module's shape follows), it is
    //! deliberately free of `cfg` gates and platform types so the tables compile
    //! — and their tests execute — on any host, even though the AppKit caller
    //! (`macos::events`) itself is only ever clippy-linted in CI,
    //! never linked or run.
    //!
    //! # References
    //!
    //! macOS virtual keycodes are position-based (they name the physical key,
    //! not the character it types) and are defined once, as the `kVK_*` constants
    //! in Apple's Carbon `HIToolbox/Events.h` — still the canonical source; the
    //! [`kvk`] module transcribes it. The `Code` each keycode maps to follows the
    //! W3C uievents-code registry (<https://www.w3.org/TR/uievents-code/>) as
    //! implemented by Firefox (`NativeKeyToDOMCodeName.h`, the `CODE_MAP_MAC`
    //! rows) and winit's macOS backend (winit 0.30
    //! `platform_impl/macos/event.rs`, `scancode_to_physicalkey`). Where those
    //! two disagree the table follows Apple's header and Firefox, and the
    //! divergence is commented at the arm.
    //!
    //! # Modifier keys
    //!
    //! AppKit reports modifier keys through `flagsChanged:`, not
    //! `keyDown:`/`keyUp:`: the event names the key that changed and the
    //! flags after the change, never whether it went down.
    //! [`modifier_down`] reads that from the flags, side by side where the
    //! device-dependent bits tell the left key from the right one.

    #![forbid(unsafe_code)]

    use flui_platform::input::keyboard::{Code, Key, NamedKey};

    /// Apple's `kVK_*` virtual keycodes, from Carbon `HIToolbox/Events.h`.
    ///
    /// `ANSI_*` names mean "the key in this position on a US (ANSI) keyboard" —
    /// the keycode itself is layout-independent. Raw `u16` (the width of
    /// `NSEvent.keyCode`) rather than a binding crate's type so this module
    /// compiles on every host.
    #[expect(
        missing_docs,
        reason = "each constant is a `kVK_*` code named by Carbon's `HIToolbox/Events.h`, so the name is its documentation"
    )]
    pub mod kvk {
        pub const ANSI_A: u16 = 0x00;
        pub const ANSI_S: u16 = 0x01;
        pub const ANSI_D: u16 = 0x02;
        pub const ANSI_F: u16 = 0x03;
        pub const ANSI_H: u16 = 0x04;
        pub const ANSI_G: u16 = 0x05;
        pub const ANSI_Z: u16 = 0x06;
        pub const ANSI_X: u16 = 0x07;
        pub const ANSI_C: u16 = 0x08;
        pub const ANSI_V: u16 = 0x09;
        pub const ISO_SECTION: u16 = 0x0A;
        pub const ANSI_B: u16 = 0x0B;
        pub const ANSI_Q: u16 = 0x0C;
        pub const ANSI_W: u16 = 0x0D;
        pub const ANSI_E: u16 = 0x0E;
        pub const ANSI_R: u16 = 0x0F;
        pub const ANSI_Y: u16 = 0x10;
        pub const ANSI_T: u16 = 0x11;
        pub const ANSI_1: u16 = 0x12;
        pub const ANSI_2: u16 = 0x13;
        pub const ANSI_3: u16 = 0x14;
        pub const ANSI_4: u16 = 0x15;
        pub const ANSI_6: u16 = 0x16;
        pub const ANSI_5: u16 = 0x17;
        pub const ANSI_EQUAL: u16 = 0x18;
        pub const ANSI_9: u16 = 0x19;
        pub const ANSI_7: u16 = 0x1A;
        pub const ANSI_MINUS: u16 = 0x1B;
        pub const ANSI_8: u16 = 0x1C;
        pub const ANSI_0: u16 = 0x1D;
        pub const ANSI_RIGHT_BRACKET: u16 = 0x1E;
        pub const ANSI_O: u16 = 0x1F;
        pub const ANSI_U: u16 = 0x20;
        pub const ANSI_LEFT_BRACKET: u16 = 0x21;
        pub const ANSI_I: u16 = 0x22;
        pub const ANSI_P: u16 = 0x23;
        pub const RETURN: u16 = 0x24;
        pub const ANSI_L: u16 = 0x25;
        pub const ANSI_J: u16 = 0x26;
        pub const ANSI_QUOTE: u16 = 0x27;
        pub const ANSI_K: u16 = 0x28;
        pub const ANSI_SEMICOLON: u16 = 0x29;
        pub const ANSI_BACKSLASH: u16 = 0x2A;
        pub const ANSI_COMMA: u16 = 0x2B;
        pub const ANSI_SLASH: u16 = 0x2C;
        pub const ANSI_N: u16 = 0x2D;
        pub const ANSI_M: u16 = 0x2E;
        pub const ANSI_PERIOD: u16 = 0x2F;
        pub const TAB: u16 = 0x30;
        pub const SPACE: u16 = 0x31;
        pub const ANSI_GRAVE: u16 = 0x32;
        /// `kVK_Delete` is the key labeled "delete" on Apple keyboards — the
        /// BACKSPACE position; forward delete is [`FORWARD_DELETE`].
        pub const DELETE: u16 = 0x33;
        pub const ESCAPE: u16 = 0x35;
        pub const RIGHT_COMMAND: u16 = 0x36;
        pub const COMMAND: u16 = 0x37;
        pub const SHIFT: u16 = 0x38;
        pub const CAPS_LOCK: u16 = 0x39;
        pub const OPTION: u16 = 0x3A;
        pub const CONTROL: u16 = 0x3B;
        pub const RIGHT_SHIFT: u16 = 0x3C;
        pub const RIGHT_OPTION: u16 = 0x3D;
        pub const RIGHT_CONTROL: u16 = 0x3E;
        pub const FUNCTION: u16 = 0x3F;
        pub const F17: u16 = 0x40;
        pub const ANSI_KEYPAD_DECIMAL: u16 = 0x41;
        pub const ANSI_KEYPAD_MULTIPLY: u16 = 0x43;
        pub const ANSI_KEYPAD_PLUS: u16 = 0x45;
        /// The numpad "clear" key — the NumLock position of a PC numpad.
        pub const ANSI_KEYPAD_CLEAR: u16 = 0x47;
        pub const VOLUME_UP: u16 = 0x48;
        pub const VOLUME_DOWN: u16 = 0x49;
        pub const MUTE: u16 = 0x4A;
        pub const ANSI_KEYPAD_DIVIDE: u16 = 0x4B;
        pub const ANSI_KEYPAD_ENTER: u16 = 0x4C;
        pub const ANSI_KEYPAD_MINUS: u16 = 0x4E;
        pub const F18: u16 = 0x4F;
        pub const F19: u16 = 0x50;
        pub const ANSI_KEYPAD_EQUALS: u16 = 0x51;
        pub const ANSI_KEYPAD_0: u16 = 0x52;
        pub const ANSI_KEYPAD_1: u16 = 0x53;
        pub const ANSI_KEYPAD_2: u16 = 0x54;
        pub const ANSI_KEYPAD_3: u16 = 0x55;
        pub const ANSI_KEYPAD_4: u16 = 0x56;
        pub const ANSI_KEYPAD_5: u16 = 0x57;
        pub const ANSI_KEYPAD_6: u16 = 0x58;
        pub const ANSI_KEYPAD_7: u16 = 0x59;
        pub const F20: u16 = 0x5A;
        pub const ANSI_KEYPAD_8: u16 = 0x5B;
        pub const ANSI_KEYPAD_9: u16 = 0x5C;
        pub const JIS_YEN: u16 = 0x5D;
        pub const JIS_UNDERSCORE: u16 = 0x5E;
        pub const JIS_KEYPAD_COMMA: u16 = 0x5F;
        pub const F5: u16 = 0x60;
        pub const F6: u16 = 0x61;
        pub const F7: u16 = 0x62;
        pub const F3: u16 = 0x63;
        pub const F8: u16 = 0x64;
        pub const F9: u16 = 0x65;
        pub const JIS_EISU: u16 = 0x66;
        pub const F11: u16 = 0x67;
        pub const JIS_KANA: u16 = 0x68;
        pub const F13: u16 = 0x69;
        pub const F16: u16 = 0x6A;
        pub const F14: u16 = 0x6B;
        pub const F10: u16 = 0x6D;
        /// The PC-keyboard Menu key. `Events.h` defines no constant for `0x6E`;
        /// Firefox and Chromium both map it to `ContextMenu`.
        pub const PC_MENU: u16 = 0x6E;
        pub const F12: u16 = 0x6F;
        pub const F15: u16 = 0x71;
        /// The Help key on Apple pro keyboards — the Insert position of a PC
        /// keyboard, and `Insert` is what winit's macOS backend and Chromium call
        /// it (Firefox says `Help`); this table sides with winit.
        pub const HELP: u16 = 0x72;
        pub const HOME: u16 = 0x73;
        pub const PAGE_UP: u16 = 0x74;
        pub const FORWARD_DELETE: u16 = 0x75;
        pub const F4: u16 = 0x76;
        pub const END: u16 = 0x77;
        pub const F2: u16 = 0x78;
        pub const PAGE_DOWN: u16 = 0x79;
        pub const F1: u16 = 0x7A;
        pub const LEFT_ARROW: u16 = 0x7B;
        pub const RIGHT_ARROW: u16 = 0x7C;
        pub const DOWN_ARROW: u16 = 0x7D;
        pub const UP_ARROW: u16 = 0x7E;
    }

    /// Map an `NSEvent.keyCode` (a `kVK_*` virtual keycode) to the W3C `code`
    /// value naming the physical key.
    ///
    /// Two arms deliberately diverge from winit's macOS backend's table, both
    /// toward Apple's `Events.h` and Firefox:
    ///
    /// - **Volume keys.** `Events.h` says `kVK_VolumeUp`/`Down`/`Mute` are
    ///   `0x48`/`0x49`/`0x4A`; winit maps `0x49 → VolumeUp` and `0x4A →
    ///   VolumeDown` (dropping Mute), one code off, with a `TODO` in its own
    ///   source questioning the choice.
    /// - **The ISO section key** (`0x0A`, between Left Shift and Z on ISO
    ///   boards). The registry and Firefox name that position `IntlBackslash`;
    ///   winit maps it to `Backquote` because German QWERTZ prints `^` there.
    pub fn keycode_to_code(key_code: u16) -> Code {
        match key_code {
            kvk::ANSI_A => Code::KeyA,
            kvk::ANSI_S => Code::KeyS,
            kvk::ANSI_D => Code::KeyD,
            kvk::ANSI_F => Code::KeyF,
            kvk::ANSI_H => Code::KeyH,
            kvk::ANSI_G => Code::KeyG,
            kvk::ANSI_Z => Code::KeyZ,
            kvk::ANSI_X => Code::KeyX,
            kvk::ANSI_C => Code::KeyC,
            kvk::ANSI_V => Code::KeyV,
            kvk::ISO_SECTION => Code::IntlBackslash,
            kvk::ANSI_B => Code::KeyB,
            kvk::ANSI_Q => Code::KeyQ,
            kvk::ANSI_W => Code::KeyW,
            kvk::ANSI_E => Code::KeyE,
            kvk::ANSI_R => Code::KeyR,
            kvk::ANSI_Y => Code::KeyY,
            kvk::ANSI_T => Code::KeyT,
            kvk::ANSI_1 => Code::Digit1,
            kvk::ANSI_2 => Code::Digit2,
            kvk::ANSI_3 => Code::Digit3,
            kvk::ANSI_4 => Code::Digit4,
            kvk::ANSI_6 => Code::Digit6,
            kvk::ANSI_5 => Code::Digit5,
            kvk::ANSI_EQUAL => Code::Equal,
            kvk::ANSI_9 => Code::Digit9,
            kvk::ANSI_7 => Code::Digit7,
            kvk::ANSI_MINUS => Code::Minus,
            kvk::ANSI_8 => Code::Digit8,
            kvk::ANSI_0 => Code::Digit0,
            kvk::ANSI_RIGHT_BRACKET => Code::BracketRight,
            kvk::ANSI_O => Code::KeyO,
            kvk::ANSI_U => Code::KeyU,
            kvk::ANSI_LEFT_BRACKET => Code::BracketLeft,
            kvk::ANSI_I => Code::KeyI,
            kvk::ANSI_P => Code::KeyP,
            kvk::RETURN => Code::Enter,
            kvk::ANSI_L => Code::KeyL,
            kvk::ANSI_J => Code::KeyJ,
            kvk::ANSI_QUOTE => Code::Quote,
            kvk::ANSI_K => Code::KeyK,
            kvk::ANSI_SEMICOLON => Code::Semicolon,
            kvk::ANSI_BACKSLASH => Code::Backslash,
            kvk::ANSI_COMMA => Code::Comma,
            kvk::ANSI_SLASH => Code::Slash,
            kvk::ANSI_N => Code::KeyN,
            kvk::ANSI_M => Code::KeyM,
            kvk::ANSI_PERIOD => Code::Period,
            kvk::TAB => Code::Tab,
            kvk::SPACE => Code::Space,
            kvk::ANSI_GRAVE => Code::Backquote,
            kvk::DELETE => Code::Backspace,
            kvk::ESCAPE => Code::Escape,
            kvk::RIGHT_COMMAND => Code::MetaRight,
            kvk::COMMAND => Code::MetaLeft,
            kvk::SHIFT => Code::ShiftLeft,
            kvk::CAPS_LOCK => Code::CapsLock,
            kvk::OPTION => Code::AltLeft,
            kvk::CONTROL => Code::ControlLeft,
            kvk::RIGHT_SHIFT => Code::ShiftRight,
            kvk::RIGHT_OPTION => Code::AltRight,
            kvk::RIGHT_CONTROL => Code::ControlRight,
            kvk::FUNCTION => Code::Fn,
            kvk::F17 => Code::F17,
            kvk::ANSI_KEYPAD_DECIMAL => Code::NumpadDecimal,
            kvk::ANSI_KEYPAD_MULTIPLY => Code::NumpadMultiply,
            kvk::ANSI_KEYPAD_PLUS => Code::NumpadAdd,
            // The registry names the numpad-clear position NumLock (it IS the
            // NumLock key of a PC numpad).
            kvk::ANSI_KEYPAD_CLEAR => Code::NumLock,
            kvk::VOLUME_UP => Code::AudioVolumeUp,
            kvk::VOLUME_DOWN => Code::AudioVolumeDown,
            kvk::MUTE => Code::AudioVolumeMute,
            kvk::ANSI_KEYPAD_DIVIDE => Code::NumpadDivide,
            kvk::ANSI_KEYPAD_ENTER => Code::NumpadEnter,
            kvk::ANSI_KEYPAD_MINUS => Code::NumpadSubtract,
            kvk::F18 => Code::F18,
            kvk::F19 => Code::F19,
            kvk::ANSI_KEYPAD_EQUALS => Code::NumpadEqual,
            kvk::ANSI_KEYPAD_0 => Code::Numpad0,
            kvk::ANSI_KEYPAD_1 => Code::Numpad1,
            kvk::ANSI_KEYPAD_2 => Code::Numpad2,
            kvk::ANSI_KEYPAD_3 => Code::Numpad3,
            kvk::ANSI_KEYPAD_4 => Code::Numpad4,
            kvk::ANSI_KEYPAD_5 => Code::Numpad5,
            kvk::ANSI_KEYPAD_6 => Code::Numpad6,
            kvk::ANSI_KEYPAD_7 => Code::Numpad7,
            kvk::F20 => Code::F20,
            kvk::ANSI_KEYPAD_8 => Code::Numpad8,
            kvk::ANSI_KEYPAD_9 => Code::Numpad9,
            kvk::JIS_YEN => Code::IntlYen,
            kvk::JIS_UNDERSCORE => Code::IntlRo,
            kvk::JIS_KEYPAD_COMMA => Code::NumpadComma,
            kvk::F5 => Code::F5,
            kvk::F6 => Code::F6,
            kvk::F7 => Code::F7,
            kvk::F3 => Code::F3,
            kvk::F8 => Code::F8,
            kvk::F9 => Code::F9,
            kvk::JIS_EISU => Code::Lang2,
            kvk::F11 => Code::F11,
            kvk::JIS_KANA => Code::Lang1,
            kvk::F13 => Code::F13,
            kvk::F16 => Code::F16,
            kvk::F14 => Code::F14,
            kvk::F10 => Code::F10,
            kvk::PC_MENU => Code::ContextMenu,
            kvk::F12 => Code::F12,
            kvk::F15 => Code::F15,
            kvk::HELP => Code::Insert,
            kvk::HOME => Code::Home,
            kvk::PAGE_UP => Code::PageUp,
            kvk::FORWARD_DELETE => Code::Delete,
            kvk::F4 => Code::F4,
            kvk::END => Code::End,
            kvk::F2 => Code::F2,
            kvk::PAGE_DOWN => Code::PageDown,
            kvk::F1 => Code::F1,
            kvk::LEFT_ARROW => Code::ArrowLeft,
            kvk::RIGHT_ARROW => Code::ArrowRight,
            kvk::DOWN_ARROW => Code::ArrowDown,
            kvk::UP_ARROW => Code::ArrowUp,
            _ => Code::Unidentified,
        }
    }

    /// The named `Key` a keycode resolves to *before* the backend consults
    /// `NSEvent.characters` — `None` means "let the characters text decide".
    ///
    /// This intercept exists because for these keys `characters` is not typeable
    /// text: editing/navigation/function keys deliver control characters or
    /// Unicode private-use-area codepoints (`NSUpArrowFunctionKey` is `U+F700`,
    /// `NSF13FunctionKey` is `U+F70A`, …), which would otherwise ship as
    /// garbage `Key::Character` values. Letters, digits, and punctuation return
    /// `None` on purpose: their `characters` string is the layout- and
    /// modifier-aware translation (the macOS analogue of the Win32 `WM_CHAR`
    /// merge in [`super::keys`]) and must keep winning.
    pub fn keycode_to_key(key_code: u16) -> Option<Key> {
        let named = match key_code {
            kvk::LEFT_ARROW => NamedKey::ArrowLeft,
            kvk::RIGHT_ARROW => NamedKey::ArrowRight,
            kvk::DOWN_ARROW => NamedKey::ArrowDown,
            kvk::UP_ARROW => NamedKey::ArrowUp,

            kvk::F1 => NamedKey::F1,
            kvk::F2 => NamedKey::F2,
            kvk::F3 => NamedKey::F3,
            kvk::F4 => NamedKey::F4,
            kvk::F5 => NamedKey::F5,
            kvk::F6 => NamedKey::F6,
            kvk::F7 => NamedKey::F7,
            kvk::F8 => NamedKey::F8,
            kvk::F9 => NamedKey::F9,
            kvk::F10 => NamedKey::F10,
            kvk::F11 => NamedKey::F11,
            kvk::F12 => NamedKey::F12,
            kvk::F13 => NamedKey::F13,
            kvk::F14 => NamedKey::F14,
            kvk::F15 => NamedKey::F15,
            kvk::F16 => NamedKey::F16,
            kvk::F17 => NamedKey::F17,
            kvk::F18 => NamedKey::F18,
            kvk::F19 => NamedKey::F19,
            kvk::F20 => NamedKey::F20,

            // Both Enter keys report the same logical key; the numpad one is
            // distinguished by its `code`/`location`.
            kvk::RETURN | kvk::ANSI_KEYPAD_ENTER => NamedKey::Enter,
            kvk::TAB => NamedKey::Tab,
            kvk::DELETE => NamedKey::Backspace,
            kvk::ESCAPE => NamedKey::Escape,
            kvk::FORWARD_DELETE => NamedKey::Delete,
            kvk::HOME => NamedKey::Home,
            kvk::END => NamedKey::End,
            kvk::PAGE_UP => NamedKey::PageUp,
            kvk::PAGE_DOWN => NamedKey::PageDown,
            // Insert, matching this key's `Code` (see [`kvk::HELP`]).
            kvk::HELP => NamedKey::Insert,
            kvk::PC_MENU => NamedKey::ContextMenu,
            // Keypad Clear delivers the PUA scalar `NSClearLineFunctionKey`
            // (U+F739, AppKit `NSEvent.h`) as its `characters`; its W3C `key`
            // value is `Clear` (Firefox maps `kVK_ANSI_KeypadClear` so), even
            // though its physical `code` is the registry's NumLock position.
            kvk::ANSI_KEYPAD_CLEAR => NamedKey::Clear,

            // Modifiers arrive via `flagsChanged:`, not `keyDown:` (see the
            // module doc).
            kvk::SHIFT | kvk::RIGHT_SHIFT => NamedKey::Shift,
            kvk::CONTROL | kvk::RIGHT_CONTROL => NamedKey::Control,
            kvk::OPTION | kvk::RIGHT_OPTION => NamedKey::Alt,
            kvk::COMMAND | kvk::RIGHT_COMMAND => NamedKey::Meta,
            kvk::CAPS_LOCK => NamedKey::CapsLock,
            kvk::FUNCTION => NamedKey::Fn,

            kvk::VOLUME_UP => NamedKey::AudioVolumeUp,
            kvk::VOLUME_DOWN => NamedKey::AudioVolumeDown,
            kvk::MUTE => NamedKey::AudioVolumeMute,

            kvk::JIS_EISU => NamedKey::Eisu,
            kvk::JIS_KANA => NamedKey::KanaMode,

            // Space types text but its `characters` IS the space — still, keep
            // the historical intercept so the key never depends on the
            // characters path.
            kvk::SPACE => return Some(Key::character(" ")),

            _ => return None,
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

    /// Whether the modifier key `key_code` is down after a `flagsChanged:`
    /// whose `modifierFlags` are `modifier_flags`; `None` for a key that is
    /// not a modifier.
    ///
    /// A side's own bit decides when the event carries device-dependent bits,
    /// so releasing the right Shift while the left one is held reads as a
    /// release; an event that carries none falls back to the shared flag.
    /// Caps Lock is down while its lock is on, so each toggle reads as one
    /// press or one release.
    pub fn modifier_down(key_code: u16, modifier_flags: usize) -> Option<bool> {
        let (side, shared) = match key_code {
            kvk::SHIFT => (Some(flags::LEFT_SHIFT), flags::SHIFT),
            kvk::RIGHT_SHIFT => (Some(flags::RIGHT_SHIFT), flags::SHIFT),
            kvk::CONTROL => (Some(flags::LEFT_CONTROL), flags::CONTROL),
            kvk::RIGHT_CONTROL => (Some(flags::RIGHT_CONTROL), flags::CONTROL),
            kvk::OPTION => (Some(flags::LEFT_OPTION), flags::OPTION),
            kvk::RIGHT_OPTION => (Some(flags::RIGHT_OPTION), flags::OPTION),
            kvk::COMMAND => (Some(flags::LEFT_COMMAND), flags::COMMAND),
            kvk::RIGHT_COMMAND => (Some(flags::RIGHT_COMMAND), flags::COMMAND),
            kvk::CAPS_LOCK => (None, flags::CAPS_LOCK),
            kvk::FUNCTION => (None, flags::FUNCTION),
            _ => return None,
        };
        let bit = side
            .filter(|_| modifier_flags & flags::DEVICE != 0)
            .unwrap_or(shared);
        Some(modifier_flags & bit != 0)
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
    pub fn typed_text<'a>(
        characters: &'a str,
        ignoring_modifiers: &'a str,
        control: bool,
    ) -> &'a str {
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

    /// Whether a `doCommandBySelector:` callback for `key_code` only finished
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
    pub(crate) const fn ends_marked_text(key_code: u16, had_marked_text: bool) -> bool {
        had_marked_text && matches!(key_code, kvk::RETURN | kvk::ANSI_KEYPAD_ENTER)
    }

    #[cfg(test)]
    mod tests {
        use super::{ends_marked_text, flags, kvk, modifier_down, typed_text};

        #[test]
        fn a_modifier_key_reads_its_own_side() {
            let left = flags::SHIFT | flags::LEFT_SHIFT;
            for (name, key_code, modifier_flags, down) in [
                ("left pressed", kvk::SHIFT, left, Some(true)),
                (
                    "right pressed while left held",
                    kvk::RIGHT_SHIFT,
                    left | flags::RIGHT_SHIFT,
                    Some(true),
                ),
                (
                    "right released, left held",
                    kvk::RIGHT_SHIFT,
                    left,
                    Some(false),
                ),
                ("last released", kvk::SHIFT, 0, Some(false)),
                (
                    "no device bits: the shared flag",
                    kvk::RIGHT_COMMAND,
                    flags::COMMAND,
                    Some(true),
                ),
                ("Caps Lock on", kvk::CAPS_LOCK, flags::CAPS_LOCK, Some(true)),
                ("Caps Lock off", kvk::CAPS_LOCK, 0, Some(false)),
                ("Fn", kvk::FUNCTION, flags::FUNCTION, Some(true)),
                ("not a modifier", kvk::ANSI_A, flags::SHIFT, None),
            ] {
                assert_eq!(modifier_down(key_code, modifier_flags), down, "{name}");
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
            for (name, key_code, had_marked_text, swallowed) in [
                ("Return with marked text", kvk::RETURN, true, true),
                (
                    "Numpad Enter with marked text",
                    kvk::ANSI_KEYPAD_ENTER,
                    true,
                    true,
                ),
                ("Return without marked text", kvk::RETURN, false, false),
                (
                    "Numpad Enter without marked text",
                    kvk::ANSI_KEYPAD_ENTER,
                    false,
                    false,
                ),
                ("Tab with marked text", kvk::TAB, true, false),
                ("Escape with marked text", kvk::ESCAPE, true, false),
                ("Backspace with marked text", kvk::DELETE, true, false),
                ("Arrow with marked text", kvk::LEFT_ARROW, true, false),
                ("Letter with marked text", kvk::ANSI_A, true, false),
            ] {
                assert_eq!(
                    ends_marked_text(key_code, had_marked_text),
                    swallowed,
                    "{name}"
                );
            }
        }
    }
}

#[cfg(any(target_os = "macos", target_os = "ios", test))]
pub(crate) mod wheel {
    //! AppKit's wheel step. An `NSEvent`'s `scrollingDeltaX` and
    //! `scrollingDeltaY` move the content, in points when the device reports
    //! `hasPreciseScrollingDeltas` (a trackpad, a precise mouse) and in lines
    //! otherwise; they go through the one wheel rule, and a step it refuses is
    //! zero in its unit.

    #![forbid(unsafe_code)]

    use flui_platform::input::pointer::{ScrollDelta, ScrollPrecision, ScrollUnit};

    use crate::input::scroll::{WheelAmount, wheel_step};

    /// The step and precision of a scroll event whose deltas are
    /// `scrolling_delta_x` and `scrolling_delta_y`, precise or not.
    pub(crate) fn step(
        precise: bool,
        scrolling_delta_x: f64,
        scrolling_delta_y: f64,
    ) -> (ScrollDelta, ScrollPrecision) {
        let (unit, precision) = if precise {
            (ScrollUnit::Pixels, ScrollPrecision::Precise)
        } else {
            (ScrollUnit::Lines, ScrollPrecision::Notched)
        };
        let delta = wheel_step(
            unit,
            WheelAmount::content(scrolling_delta_x),
            WheelAmount::content(scrolling_delta_y),
        )
        .unwrap_or_else(|_| ScrollDelta::zero(unit));
        (delta, precision)
    }

    /// The step of a UIKit discrete scroll (a mouse wheel's notches), which
    /// the pan recognizer reports as a translation in points.
    #[cfg(any(target_os = "ios", test))]
    pub(crate) fn notched_points(dx: f64, dy: f64) -> (ScrollDelta, ScrollPrecision) {
        let delta = wheel_step(
            ScrollUnit::Pixels,
            WheelAmount::content(dx),
            WheelAmount::content(dy),
        )
        .unwrap_or_else(|_| ScrollDelta::zero(ScrollUnit::Pixels));
        (delta, ScrollPrecision::Notched)
    }
}

#[cfg(any(target_os = "macos", test))]
pub(crate) mod force {
    //! A Force Touch trackpad's pressure across one click. AppKit reports it
    //! only on `NSEventTypePressure` events, between the press and the
    //! release, while the drags between them carry none; and a force click
    //! starts a second stage whose normalized curve begins again at zero.
    //! The click's pressure is the first stage's latest reading, carried
    //! onto the drags and held full through the second stage.

    #![forbid(unsafe_code)]

    /// The pressure of the click in progress.
    #[derive(Debug, Default)]
    pub(crate) struct ForceClick {
        pressure: Option<f64>,
    }

    impl ForceClick {
        /// A press or release: the next click starts unread.
        pub(crate) fn reset(&mut self) {
            self.pressure = None;
        }

        /// The click's pressure after a pressure event at `stage` reading
        /// `pressure`. A first-stage reading outside `0..=1` is no reading
        /// and keeps the last one; stage 0 means the trackpad no longer reads
        /// a click.
        pub(crate) fn pressure_event(&mut self, stage: isize, pressure: f32) -> Option<f64> {
            match stage {
                0 => self.pressure = None,
                1 => {
                    let pressure = f64::from(pressure);
                    if (0.0..=1.0).contains(&pressure) {
                        self.pressure = Some(pressure);
                    }
                }
                _ => self.pressure = Some(1.0),
            }
            self.pressure
        }

        /// The pressure a drag within the click carries.
        pub(crate) fn drag(&self) -> Option<f64> {
            self.pressure
        }
    }

    #[cfg(test)]
    mod tests {
        use super::ForceClick;

        #[test]
        fn a_force_click_keeps_its_pressure_across_drags_and_stages() {
            let mut click = ForceClick::default();
            assert_eq!(click.drag(), None, "an unread click");
            assert_eq!(click.pressure_event(1, 0.25), Some(0.25));
            assert_eq!(click.drag(), Some(0.25), "a drag carries the reading");
            assert_eq!(click.pressure_event(1, f32::NAN), Some(0.25), "no reading");
            assert_eq!(click.pressure_event(1, 0.75), Some(0.75));
            assert_eq!(
                click.pressure_event(2, 0.0),
                Some(1.0),
                "the second stage holds the first full"
            );
            assert_eq!(click.drag(), Some(1.0));
            assert_eq!(click.pressure_event(1, 0.5), Some(0.5), "back to the first");
            assert_eq!(click.pressure_event(0, 0.0), None, "no click read");
            click.pressure_event(1, 0.5);
            click.reset();
            assert_eq!(click.drag(), None, "the next click starts unread");
        }
    }
}

#[cfg(any(target_os = "macos", test))]
pub(crate) mod tablet {
    //! AppKit tablet proximity and pen-point readings, kept pure so unit tests
    //! run on every host.

    #![forbid(unsafe_code)]

    use flui_platform::input::pointer::PenTool;

    use crate::input::assembly::{PenAngles, RawSensors};

    /// The AppKit `NSPointingDeviceType` values that carry stylus state.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(crate) enum PointingDeviceKind {
        /// `NSPointingDeviceType::Pen` (stylus tip).
        Pen,
        /// `NSPointingDeviceType::Eraser` (stylus tail).
        Eraser,
        /// Cursor puck or unknown pointing device.
        Other,
    }

    /// What a `TabletProximity` event changed for the active stylus.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(crate) enum ProximityChange {
        /// A stylus entered proximity with this tool.
        Entered(PenTool),
        /// The previously active stylus left proximity.
        Left(PenTool),
        /// No stylus state changed.
        Unchanged,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    struct ActivePen {
        device_id: usize,
        tool: PenTool,
    }

    /// Tracks which stylus tool is currently in tablet proximity on macOS.
    #[derive(Debug, Default)]
    pub(crate) struct TabletState {
        active: Option<ActivePen>,
    }

    impl TabletState {
        /// Record an AppKit proximity event (`isEnteringProximity`,
        /// `pointingDeviceID`, `pointingDeviceType`).
        pub(crate) fn proximity(
            &mut self,
            entering: bool,
            device_id: usize,
            kind: PointingDeviceKind,
        ) -> ProximityChange {
            let tool = match kind {
                PointingDeviceKind::Pen => Some(PenTool::Tip),
                PointingDeviceKind::Eraser => Some(PenTool::Eraser),
                PointingDeviceKind::Other => None,
            };
            if entering {
                if let Some(tool) = tool {
                    self.active = Some(ActivePen { device_id, tool });
                    return ProximityChange::Entered(tool);
                }
                if let Some(prev) = self.active.take() {
                    return ProximityChange::Left(prev.tool);
                }
                return ProximityChange::Unchanged;
            }
            if let Some(prev) = self.active
                && (prev.device_id == device_id || device_id == 0)
            {
                self.active = None;
                return ProximityChange::Left(prev.tool);
            }
            ProximityChange::Unchanged
        }

        /// The active stylus tool in proximity, if any.
        pub(crate) fn active_tool(&self) -> Option<PenTool> {
            self.active.map(|pen| pen.tool)
        }
    }

    /// Convert AppKit tablet sensor readings into the shared [`RawSensors`].
    ///
    /// AppKit reports `tilt` in `[-1.0, 1.0]` along each axis (corresponding to
    /// `[-90, 90]` degrees), `pressure` in `[0.0, 1.0]`, `tangentialPressure`
    /// in `[-1.0, 1.0]`, and `rotation` in degrees. Non-finite values are
    /// dropped.
    pub(crate) fn sensors(
        pressure: f32,
        tangential_pressure: f32,
        tilt_x: f64,
        tilt_y: f64,
        rotation_degrees: f32,
    ) -> RawSensors {
        let angles = (tilt_x.is_finite() && tilt_y.is_finite()).then(|| PenAngles::TiltDegrees {
            x: tilt_x.clamp(-1.0, 1.0) * 90.0,
            y: tilt_y.clamp(-1.0, 1.0) * 90.0,
        });
        RawSensors {
            pressure: pressure.is_finite().then(|| f64::from(pressure)),
            tangential_pressure: tangential_pressure
                .is_finite()
                .then(|| f64::from(tangential_pressure)),
            angles,
            twist_degrees: rotation_degrees
                .is_finite()
                .then(|| f64::from(rotation_degrees)),
            contact_size: None,
        }
    }

    #[cfg(test)]
    mod tests {
        use flui_platform::input::pointer::PenTool;

        use super::{PointingDeviceKind, ProximityChange, TabletState, sensors};
        use crate::input::assembly::PenAngles;

        #[test]
        fn tablet_proximity_tracks_tip_and_eraser_transitions() {
            let mut state = TabletState::default();
            assert_eq!(state.active_tool(), None);

            assert_eq!(
                state.proximity(true, 42, PointingDeviceKind::Pen),
                ProximityChange::Entered(PenTool::Tip)
            );
            assert_eq!(state.active_tool(), Some(PenTool::Tip));

            // Leaving with a different device id does not clear the active pen.
            assert_eq!(
                state.proximity(false, 99, PointingDeviceKind::Pen),
                ProximityChange::Unchanged
            );
            assert_eq!(state.active_tool(), Some(PenTool::Tip));

            // Flipping to the eraser updates the active tool.
            assert_eq!(
                state.proximity(true, 43, PointingDeviceKind::Eraser),
                ProximityChange::Entered(PenTool::Eraser)
            );
            assert_eq!(state.active_tool(), Some(PenTool::Eraser));

            assert_eq!(
                state.proximity(false, 43, PointingDeviceKind::Eraser),
                ProximityChange::Left(PenTool::Eraser)
            );
            assert_eq!(state.active_tool(), None);

            // Entering with a non-pen pointing device clears an active pen.
            assert_eq!(
                state.proximity(true, 44, PointingDeviceKind::Pen),
                ProximityChange::Entered(PenTool::Tip)
            );
            assert_eq!(
                state.proximity(true, 45, PointingDeviceKind::Other),
                ProximityChange::Left(PenTool::Tip)
            );
            assert_eq!(state.active_tool(), None);
        }

        #[test]
        fn tablet_sensors_map_tilt_pressure_and_twist_and_drop_non_finite() {
            let s = sensors(0.75, -0.25, 0.5, -0.5, 180.0);
            assert_eq!(s.pressure, Some(0.75));
            assert_eq!(s.tangential_pressure, Some(-0.25));
            assert_eq!(s.angles, Some(PenAngles::TiltDegrees { x: 45.0, y: -45.0 }));
            assert_eq!(s.twist_degrees, Some(180.0));

            let bad = sensors(f32::NAN, f32::INFINITY, f64::NAN, 0.0, f32::NEG_INFINITY);
            assert_eq!(bad.pressure, None);
            assert_eq!(bad.tangential_pressure, None);
            assert_eq!(bad.angles, None);
            assert_eq!(bad.twist_degrees, None);
        }
    }
}

#[cfg(any(target_os = "macos", test))]
pub(crate) mod resting {
    //! Fingers resting on a trackpad, as AppKit's scroll phases tell it. Two
    //! fingers that touch send a scroll in `NSEventPhaseMayBegin` with no
    //! momentum: a hold begins. If they lift without moving, AppKit sends
    //! `NSEventPhaseCancelled` for a scroll that never began: the hold ends.
    //! If they move, the scroll's `NSEventPhaseBegan` cancels the hold, and
    //! the scroll goes on as a scroll.

    #![forbid(unsafe_code)]

    use flui_platform::input::pointer::TouchpadHoldPhase;

    /// A scroll event's finger phase, as far as a hold reads it.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(crate) enum FingerPhase {
        /// `NSEventPhaseMayBegin`.
        MayBegin,
        /// `NSEventPhaseBegan`.
        Began,
        /// `NSEventPhaseCancelled`.
        Cancelled,
        /// Any other phase, `NSEventPhaseNone` included.
        Other,
    }

    /// What a scroll event does to a hold.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(crate) struct HoldStep {
        /// The hold event it makes, if any.
        pub(crate) hold: Option<TouchpadHoldPhase>,
        /// Whether the event is the hold's alone, and no scroll.
        pub(crate) consumed: bool,
    }

    /// Whether fingers rest on the trackpad now.
    #[derive(Debug, Default)]
    pub(crate) struct RestingFingers {
        resting: bool,
    }

    impl RestingFingers {
        /// The step a scroll event of finger phase `fingers` makes, with
        /// `coasting` when its momentum phase is not `NSEventPhaseNone`.
        pub(crate) fn step(&mut self, fingers: FingerPhase, coasting: bool) -> HoldStep {
            let (hold, consumed) = match (fingers, self.resting) {
                (FingerPhase::MayBegin, _) if !coasting => {
                    let begins = !self.resting;
                    self.resting = true;
                    (begins.then_some(TouchpadHoldPhase::Begin), true)
                }
                (FingerPhase::Cancelled, true) => {
                    self.resting = false;
                    (Some(TouchpadHoldPhase::End), true)
                }
                (FingerPhase::Began, true) => {
                    self.resting = false;
                    (Some(TouchpadHoldPhase::Cancelled), false)
                }
                _ => (None, false),
            };
            HoldStep { hold, consumed }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::{FingerPhase, HoldStep, RestingFingers};
        use flui_platform::input::pointer::TouchpadHoldPhase;

        const fn step(hold: Option<TouchpadHoldPhase>, consumed: bool) -> HoldStep {
            HoldStep { hold, consumed }
        }

        #[test]
        fn resting_fingers_begin_a_hold_that_a_lift_ends_and_a_scroll_cancels() {
            let mut fingers = RestingFingers::default();
            let rows = [
                // Two fingers touch: a hold begins, and is no scroll.
                (
                    FingerPhase::MayBegin,
                    false,
                    step(Some(TouchpadHoldPhase::Begin), true),
                ),
                // AppKit repeats it: nothing new.
                (FingerPhase::MayBegin, false, step(None, true)),
                // They lift without moving: the hold ends.
                (
                    FingerPhase::Cancelled,
                    false,
                    step(Some(TouchpadHoldPhase::End), true),
                ),
                // A cancel with no hold is the scroll grammar's to decline.
                (FingerPhase::Cancelled, false, step(None, false)),
                // They touch and move: the scroll cancels the hold and goes on.
                (
                    FingerPhase::MayBegin,
                    false,
                    step(Some(TouchpadHoldPhase::Begin), true),
                ),
                (
                    FingerPhase::Began,
                    false,
                    step(Some(TouchpadHoldPhase::Cancelled), false),
                ),
                (FingerPhase::Other, false, step(None, false)),
                // A may-begin while the platform coasts is momentum's.
                (FingerPhase::MayBegin, true, step(None, false)),
            ];
            for (index, (phase, coasting, expected)) in rows.into_iter().enumerate() {
                assert_eq!(fingers.step(phase, coasting), expected, "row {index}");
            }
        }
    }
}

#[cfg(any(target_os = "macos", test))]
pub(crate) mod title_bar {
    //! A press on a title bar the application draws (ADR-0286 §8): where the
    //! chrome regions put a left press, and what a double-click on the bar
    //! does after the user's setting. AppKit reads the setting and moves the
    //! window; this decides. Also what a press into a window that is not key
    //! does (`acceptsFirstMouse:`): it moves the window from the bar, reaches
    //! the application marked as the first click where a first-click region
    //! holds it, and only activates the window anywhere else.

    #![forbid(unsafe_code)]

    use flui_foundation::geometry::DevicePoint;
    use flui_platform::input::regions::{
        ChromeHit, DeviceInputRegion, InputRegionKind, chrome_hit,
    };

    /// What a left press on the window does.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(crate) enum Press {
        /// It reaches the application.
        App,
        /// It moves the window, as the system's title bar does.
        Drag,
        /// The second click of a double-click on the bar: the user's setting decides
        /// ([`double_click`]).
        DoubleClick,
    }

    /// What a double-click on the title bar does, after System Settings.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(crate) enum DoubleClick {
        Zoom,
        Minimize,
        Nothing,
    }

    /// The press at `(x, y)`, the window's logical coordinates from its top-left corner,
    /// whose `click_count`-th click it is, against `regions` projected at `scale`. A
    /// point that is no device pixel reaches the application.
    fn press(
        regions: &[DeviceInputRegion],
        x: f64,
        y: f64,
        scale: f64,
        click_count: isize,
    ) -> Press {
        let Some(point) = device_point(x, y, scale) else {
            return Press::App;
        };
        match chrome_hit(regions, point) {
            // AppKit counts on through a triple click; each second one is a double-click.
            ChromeHit::Move if click_count >= 2 && click_count % 2 == 0 => Press::DoubleClick,
            ChromeHit::Move => Press::Drag,
            // The system draws the caption buttons and the resize borders: a region of
            // theirs is the application's drawing, and its press is the application's.
            _ => Press::App,
        }
    }

    /// The device pixel `(x, y)` lies in, `None` when it is not finite or past `i32`.
    fn device_point(x: f64, y: f64, scale: f64) -> Option<DevicePoint> {
        let pixel = |value: f64| {
            let device = (value * scale).floor();
            (device.is_finite() && device >= f64::from(i32::MIN) && device <= f64::from(i32::MAX))
                .then(|| {
                    #[expect(
                        clippy::cast_possible_truncation,
                        reason = "the value is a whole number inside i32's range, checked above"
                    )]
                    let device = device as i32;
                    device
                })
        };
        Some(DevicePoint::new(pixel(x)?, pixel(y)?))
    }

    /// A press as the view reads it from its `NSEvent`.
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub(crate) struct PressReading {
        /// The press is the left button's (`NSEventType::LeftMouseDown`).
        pub(crate) left: bool,
        /// Where it is, in the window's logical coordinates from its top-left
        /// corner.
        pub(crate) x: f64,
        pub(crate) y: f64,
        /// Which click of a run it is (`clickCount`).
        pub(crate) click_count: isize,
    }

    /// What the press `reading` does against `regions` projected at `scale`:
    /// the one answer both the press's delivery and `acceptsFirstMouse:`
    /// take. Only a left press can move the window.
    pub(crate) fn press_of(
        regions: &[DeviceInputRegion],
        scale: f64,
        reading: PressReading,
    ) -> Press {
        if !reading.left {
            return Press::App;
        }
        press(regions, reading.x, reading.y, scale, reading.click_count)
    }

    /// What a click into a window that is not key does (`acceptsFirstMouse:`).
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(crate) enum FirstMouse {
        /// It only makes the window key: AppKit's convention for a window's
        /// content, where the click that brings a window forward does not act
        /// on what it lands on.
        Activates,
        /// It makes the window key and moves it: a press on the move area of
        /// a title bar the application draws starts moving the window at
        /// once, as a press on the system's title bar of a window behind
        /// does.
        Moves,
        /// It makes the window key and reaches the application, marked as the
        /// first click: it landed in an [`InputRegionKind::FirstClick`]
        /// region. The region is a rough pre-filter: the gesture binding
        /// decides by the press's hit path whether it reaches a widget.
        Delivered,
    }

    impl FirstMouse {
        /// Whether AppKit delivers the press as well as activating the window:
        /// the answer to `acceptsFirstMouse:`.
        pub(crate) fn delivers(self) -> bool {
            self != Self::Activates
        }
    }

    /// Which press an `NSEvent` is: its event number (`-[NSEvent eventNumber]`)
    /// and its timestamp. The number alone does not tell presses apart:
    /// synthesized events all carry 0.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(crate) struct PressStamp {
        number: isize,
        /// The timestamp's bits (`f64::to_bits`), seconds since boot.
        timestamp: u64,
    }

    impl PressStamp {
        /// The press numbered `number` at `timestamp` seconds since boot.
        pub(crate) fn new(number: isize, timestamp: f64) -> Self {
            Self {
                number,
                timestamp: timestamp.to_bits(),
            }
        }
    }

    /// The press `acceptsFirstMouse:` last delivered as a first click, by its
    /// stamp: AppKit asks before it sends the press, and the press it then
    /// sends is marked when its stamp matches. Any press spends the ticket,
    /// so an answer whose press never came marks no later one.
    #[derive(Debug, Default)]
    pub(crate) struct FirstClickTicket(std::cell::Cell<Option<PressStamp>>);

    impl FirstClickTicket {
        /// `acceptsFirstMouse:` delivers the press `stamp` as a first click.
        pub(crate) fn issue(&self, stamp: PressStamp) {
            self.0.set(Some(stamp));
        }

        /// The press `stamp` arrived: whether it is the first click the ticket
        /// was issued for.
        pub(crate) fn redeem(&self, stamp: PressStamp) -> bool {
            self.0.take() == Some(stamp)
        }
    }

    /// What the press `reading` does when it lands in a window that is not
    /// key, against `regions` projected at `scale`. Any button's press in a
    /// first-click region is delivered: the widget there reads the button.
    pub(crate) fn first_mouse(
        regions: &[DeviceInputRegion],
        scale: f64,
        reading: PressReading,
    ) -> FirstMouse {
        match press_of(regions, scale, reading) {
            Press::Drag | Press::DoubleClick => FirstMouse::Moves,
            Press::App => {
                let accepted = regions.iter().any(|region| {
                    region.kind() == InputRegionKind::FirstClick
                        && holds_with_edges(region, reading.x, reading.y, scale)
                });
                if accepted {
                    FirstMouse::Delivered
                } else {
                    FirstMouse::Activates
                }
            }
        }
    }

    /// Whether `region`, projected at `scale`, holds the logical point
    /// `(x, y)`, its edges included: read back in logical units, as the
    /// framework's hit test counts a box. The device rectangle was rounded
    /// outward from the logical one, so this holds every point the hit test
    /// of the region's box holds, and the binding never refuses a press for
    /// lying past an edge the host let through the other way.
    fn holds_with_edges(region: &DeviceInputRegion, x: f64, y: f64, scale: f64) -> bool {
        if !(scale.is_finite() && scale > 0.0) {
            return false;
        }
        let rect = region.rect();
        let [left, top, right, bottom] =
            [rect.min.x, rect.min.y, rect.max.x, rect.max.y].map(|edge| f64::from(edge) / scale);
        left <= x && x <= right && top <= y && y <= bottom
    }

    /// What a double-click on the bar does: `action` is `AppleActionOnDoubleClick`
    /// (`Maximize`, `Minimize` or `None`), `minimize` the older
    /// `AppleMiniaturizeOnDoubleClick`, read only where the newer key is not set. Unset,
    /// the bar zooms, as on a system title bar.
    pub(crate) fn double_click(action: Option<&str>, minimize: Option<bool>) -> DoubleClick {
        match action {
            Some("Maximize" | "Fill") => DoubleClick::Zoom,
            Some("Minimize") => DoubleClick::Minimize,
            Some("None") => DoubleClick::Nothing,
            _ if minimize == Some(true) => DoubleClick::Minimize,
            _ => DoubleClick::Zoom,
        }
    }

    #[cfg(test)]
    mod tests {
        use flui_foundation::geometry::{DevicePoint, DeviceRect};
        use flui_platform::input::regions::{CaptionButton, DeviceInputRegion, InputRegionKind};

        use super::{
            DoubleClick, FirstClickTicket, FirstMouse, Press, PressReading, PressStamp,
            double_click, first_mouse, press_of,
        };

        #[test]
        fn a_left_press_on_the_bar_moves_the_window_and_a_second_click_asks_the_setting() {
            use FirstMouse::{Activates, Delivered, Moves};
            let region = |kind, left, right| {
                DeviceInputRegion::new(
                    kind,
                    DeviceRect::from_min_max(
                        DevicePoint::new(left, 0),
                        DevicePoint::new(right, 56),
                    ),
                )
            };
            let regions = [
                region(InputRegionKind::WindowMove, 0, 800),
                // A button on the bar, which takes the first click too.
                region(InputRegionKind::WindowContent, 200, 260),
                region(InputRegionKind::FirstClick, 200, 260),
                region(
                    InputRegionKind::CaptionButton(CaptionButton::Close),
                    700,
                    760,
                ),
                // Content beside the bar that takes the first click.
                region(InputRegionKind::FirstClick, 900, 1000),
            ];
            // (x, y, scale, clicks): logical points on a 2x screen; then what
            // a left press does, and what it and another button's press do
            // when they land in a window that is not key.
            let cases = [
                ((10.0, 10.0, 2.0, 1), Press::Drag, Moves, Activates),
                ((10.0, 10.0, 2.0, 2), Press::DoubleClick, Moves, Activates),
                ((10.0, 10.0, 2.0, 3), Press::Drag, Moves, Activates),
                ((10.0, 10.0, 2.0, 4), Press::DoubleClick, Moves, Activates),
                ((110.0, 10.0, 2.0, 1), Press::App, Delivered, Delivered),
                ((110.0, 10.0, 2.0, 2), Press::App, Delivered, Delivered),
                // The first pixel past the button is the bar's again; the
                // first-click pre-filter still holds the button's edge, which
                // the framework's hit test of the button includes too.
                ((130.0, 10.0, 2.0, 1), Press::Drag, Moves, Delivered),
                ((130.5, 10.0, 2.0, 1), Press::Drag, Moves, Activates),
                ((360.0, 10.0, 2.0, 1), Press::App, Activates, Activates),
                ((460.0, 10.0, 2.0, 1), Press::App, Delivered, Delivered),
                ((460.0, 40.0, 2.0, 1), Press::App, Activates, Activates),
                ((10.0, 40.0, 2.0, 1), Press::App, Activates, Activates),
                ((99.9, 10.0, 2.0, 1), Press::Drag, Moves, Activates),
                ((f64::NAN, 10.0, 2.0, 1), Press::App, Activates, Activates),
                ((1e12, 10.0, 2.0, 1), Press::App, Activates, Activates),
            ];
            for ((x, y, scale, clicks), expected, left_first, other_first) in cases {
                // The reading the view makes of a left press, through the one
                // answer its delivery and `acceptsFirstMouse:` both take.
                let left = PressReading {
                    left: true,
                    x,
                    y,
                    click_count: clicks,
                };
                let at = format!("({x}, {y}) at {scale}x, click {clicks}");
                assert_eq!(press_of(&regions, scale, left), expected, "{at}");
                assert_eq!(
                    first_mouse(&regions, scale, left),
                    left_first,
                    "{at}, into an inactive window"
                );
                assert_eq!(left_first.delivers(), left_first != Activates);
                // Any other button reaches the application; into an inactive
                // window only a first-click region delivers it.
                let other = PressReading {
                    left: false,
                    ..left
                };
                assert_eq!(
                    press_of(&regions, scale, other),
                    Press::App,
                    "{at}, another button"
                );
                assert_eq!(
                    first_mouse(&regions, scale, other),
                    other_first,
                    "{at}, another button into an inactive window"
                );
            }
        }

        #[test]
        fn a_first_click_is_marked_only_on_the_press_it_was_answered_for() {
            let press = PressStamp::new;
            let ticket = FirstClickTicket::default();
            assert!(!ticket.redeem(press(7, 1.0)), "no answer, no mark");
            ticket.issue(press(7, 1.0));
            assert!(
                ticket.redeem(press(7, 1.0)),
                "the press answered for is marked"
            );
            assert!(!ticket.redeem(press(7, 1.0)), "once");
            // An answer whose press never came marks no later press.
            ticket.issue(press(8, 2.0));
            assert!(!ticket.redeem(press(9, 2.5)));
            assert!(
                !ticket.redeem(press(8, 2.0)),
                "the press that came spent the ticket"
            );
            // Synthesized events all carry the number 0: the timestamp tells
            // a stale answer from a later press.
            ticket.issue(press(0, 3.0));
            assert!(!ticket.redeem(press(0, 3.5)));
            // A second question about the same press keeps it marked.
            ticket.issue(press(10, 4.0));
            ticket.issue(press(10, 4.0));
            assert!(ticket.redeem(press(10, 4.0)));
        }

        #[test]
        fn a_double_click_on_the_bar_does_what_system_settings_says() {
            let cases = [
                ((Some("Maximize"), None), DoubleClick::Zoom),
                ((Some("Fill"), None), DoubleClick::Zoom),
                ((Some("Minimize"), None), DoubleClick::Minimize),
                ((Some("None"), Some(true)), DoubleClick::Nothing),
                ((Some("Maximize"), Some(true)), DoubleClick::Zoom),
                ((None, Some(true)), DoubleClick::Minimize),
                ((None, Some(false)), DoubleClick::Zoom),
                ((None, None), DoubleClick::Zoom),
                ((Some("Unknown"), None), DoubleClick::Zoom),
            ];
            for ((action, minimize), expected) in cases {
                assert_eq!(
                    double_click(action, minimize),
                    expected,
                    "{action:?}, {minimize:?}"
                );
            }
        }
    }
}

#[cfg(any(target_os = "ios", test))]
pub(crate) mod indirect {
    //! An iPad's trackpad and mouse, as UIKit's gesture recognizers report
    //! them. A recognizer reports a value cumulative since its gesture began
    //! (a pan's translation, a pinch's scale, a rotation's angle) where the
    //! assembly takes each event's change, so each gesture keeps the value it
    //! last reported.

    #![forbid(unsafe_code)]

    use crate::input::assembly::GesturePhase;

    /// Where a recognizer's gesture is, from its state: `None` for a state
    /// that reports nothing (possible, failed).
    pub(crate) fn phase(state: isize) -> Option<GesturePhase> {
        // UIGestureRecognizerState: possible, began, changed, ended,
        // cancelled, failed.
        match state {
            1 => Some(GesturePhase::Began),
            2 => Some(GesturePhase::Changed),
            3 => Some(GesturePhase::Ended),
            4 => Some(GesturePhase::Cancelled),
            _ => None,
        }
    }

    /// The last cumulative value of each indirect gesture.
    #[derive(Debug, Default)]
    pub(crate) struct IndirectGestures {
        translation: Option<(f64, f64)>,
        scale: Option<f64>,
        rotation: Option<f64>,
    }

    impl IndirectGestures {
        /// A pan's change in `phase` to `translation`; a non-finite
        /// translation moves nothing.
        pub(crate) fn translate(
            &mut self,
            phase: GesturePhase,
            translation: (f64, f64),
        ) -> (f64, f64) {
            let last = self.translation.unwrap_or((0.0, 0.0));
            let finite = translation.0.is_finite() && translation.1.is_finite();
            let now = if finite { translation } else { last };
            self.translation = keep(phase, now);
            (now.0 - last.0, now.1 - last.1)
        }

        /// A pinch's change in `phase` to `scale`, as a ratio; a scale that
        /// is not positive and finite changes nothing.
        pub(crate) fn scale(&mut self, phase: GesturePhase, scale: f64) -> f64 {
            let last = self.scale.unwrap_or(1.0);
            let now = if scale.is_finite() && scale > 0.0 {
                scale
            } else {
                last
            };
            self.scale = keep(phase, now);
            now / last
        }

        /// A rotation's change in `phase` to `radians`, clockwise.
        pub(crate) fn rotate(&mut self, phase: GesturePhase, radians: f64) -> f64 {
            let last = self.rotation.unwrap_or(0.0);
            let now = if radians.is_finite() { radians } else { last };
            self.rotation = keep(phase, now);
            now - last
        }
    }

    /// The value a gesture keeps after `phase`: none once it is over.
    fn keep<T>(phase: GesturePhase, value: T) -> Option<T> {
        matches!(phase, GesturePhase::Began | GesturePhase::Changed).then_some(value)
    }

    /// The button an indirect press is, from its event's `buttonMask`.
    pub(crate) fn button(mask: isize) -> flui_platform::input::pointer::PointerButton {
        use flui_platform::input::pointer::PointerButton;
        // UIEventButtonMask: primary 1 << 0, secondary 1 << 1.
        if mask & 0b10 != 0 && mask & 0b01 == 0 {
            PointerButton::SECONDARY
        } else {
            PointerButton::PRIMARY
        }
    }

    #[cfg(test)]
    mod tests {
        use super::{IndirectGestures, button, phase};
        use crate::input::assembly::GesturePhase::{Began, Cancelled, Changed, Ended};
        use flui_platform::input::pointer::PointerButton;

        #[test]
        fn cumulative_recognizer_values_become_changes() {
            let mut gestures = IndirectGestures::default();
            assert_eq!(gestures.translate(Began, (2.0, -1.0)), (2.0, -1.0));
            assert_eq!(gestures.translate(Changed, (5.0, -1.0)), (3.0, 0.0));
            assert_eq!(
                gestures.translate(Changed, (f64::NAN, 0.0)),
                (0.0, 0.0),
                "no reading"
            );
            assert_eq!(gestures.translate(Ended, (6.0, 1.0)), (1.0, 2.0));
            assert_eq!(
                gestures.translate(Began, (1.0, 1.0)),
                (1.0, 1.0),
                "the next pan starts from rest"
            );

            assert_eq!(gestures.scale(Began, 2.0), 2.0);
            assert_eq!(gestures.scale(Changed, 3.0), 1.5);
            assert_eq!(gestures.scale(Changed, 0.0), 1.0, "no reading");
            assert_eq!(gestures.scale(Cancelled, 1.5), 0.5);
            assert_eq!(gestures.scale(Began, 1.25), 1.25);

            assert_eq!(gestures.rotate(Began, 0.5), 0.5);
            assert_eq!(gestures.rotate(Changed, 0.25), -0.25);
            assert_eq!(gestures.rotate(Ended, 0.25), 0.0);
            assert_eq!(gestures.rotate(Began, 0.1), 0.1);
        }

        #[test]
        fn a_wheel_notch_reads_as_notched_points_and_a_trackpad_as_precise() {
            use flui_platform::input::pointer::{ScrollPrecision, ScrollUnit};
            let (notch, precision) = crate::input::apple::wheel::notched_points(0.0, 12.0);
            assert_eq!(precision, ScrollPrecision::Notched);
            assert_eq!(notch.unit(), ScrollUnit::Pixels);
            let (_, precision) = crate::input::apple::wheel::step(true, 0.0, 12.0);
            assert_eq!(precision, ScrollPrecision::Precise);
        }

        #[test]
        fn recognizer_states_and_buttons_read_as_uikit_documents_them() {
            let phases = [0, 1, 2, 3, 4, 5].map(phase);
            assert_eq!(
                phases,
                [
                    None,
                    Some(Began),
                    Some(Changed),
                    Some(Ended),
                    Some(Cancelled),
                    None
                ]
            );
            assert_eq!(button(0b01), PointerButton::PRIMARY);
            assert_eq!(button(0b10), PointerButton::SECONDARY);
            assert_eq!(
                button(0b11),
                PointerButton::PRIMARY,
                "the first press leads"
            );
            assert_eq!(button(0), PointerButton::PRIMARY, "no mask: a tap");
        }
    }
}

#[cfg(any(target_os = "ios", test))]
pub(crate) mod samples {
    //! A UIKit move with the touches UIKit coalesced into it and the ones it
    //! predicts, assembled as one batch.

    #![forbid(unsafe_code)]

    use crate::input::assembly::{
        Assembled, ContactRegistry, DecodeError, MoveBatch, NativeReading,
    };

    /// Assemble `current` with `coalesced`, UIKit's samples oldest first and
    /// ending with the touch itself, which is `current` and so is not attached
    /// again, and the samples UIKit `predicted` after it.
    pub(crate) fn assemble_move(
        contacts: &mut ContactRegistry,
        batch: &mut MoveBatch,
        current: &NativeReading,
        coalesced: impl IntoIterator<Item = NativeReading>,
        predicted: impl IntoIterator<Item = NativeReading>,
    ) -> Assembled {
        let mut coalesced = coalesced.into_iter().peekable();
        while let Some(sample) = coalesced.next() {
            if coalesced.peek().is_some() {
                batch.push_coalesced(sample);
            }
        }
        for sample in predicted {
            batch.push_predicted(sample);
        }
        batch
            .decode(contacts, current)
            .unwrap_or_else(DecodeError::into_inputs)
    }

    #[cfg(test)]
    mod tests {
        use super::assemble_move;
        use crate::input::assembly::{
            ContactRegistry, MoveBatch, NativeClock, NativeContact, NativeReading, ReadingAction,
            ReadingTime, decode,
        };
        use flui_platform::EventTime;
        use flui_platform::input::pointer::{
            PointerButton, PointerEvent, PointerKind, PointerSample,
        };

        fn pencil(action: ReadingAction, ms: u64, x: f64) -> NativeReading {
            NativeReading::new(
                NativeContact(0),
                PointerKind::Pen {
                    tool: flui_platform::input::pointer::PenTool::Tip,
                },
                action,
                ReadingTime::epoch(EventTime::from_nanos(ms * 1_000_000)),
            )
            .at_logical(x, 20.0)
        }

        #[test]
        fn a_uikit_move_attaches_its_coalesced_history_once_and_its_predictions() {
            let xs = |samples: &[PointerSample]| {
                samples
                    .iter()
                    .map(|sample| sample.position.get().x)
                    .collect::<Vec<_>>()
            };
            let mut contacts = ContactRegistry::new(NativeClock::epoch_only());
            let mut batch = MoveBatch::new();
            decode(
                &mut contacts,
                &pencil(ReadingAction::Press(PointerButton::PRIMARY), 10, 10.0),
            )
            .expect("valid");
            let current = pencil(ReadingAction::Move, 13, 13.0);
            let assembled = assemble_move(
                &mut contacts,
                &mut batch,
                &current,
                [11.0, 12.0, 13.0]
                    .into_iter()
                    .zip(11..)
                    .map(|(x, ms)| pencil(ReadingAction::Move, ms, x)),
                [pencil(ReadingAction::Move, 15, 15.0)],
            )
            .into_vec();
            let [input] = assembled.as_slice() else {
                panic!("one move, got {assembled:?}")
            };
            let Some(PointerEvent::Move(movement)) = input.as_pointer() else {
                panic!("a move")
            };
            assert_eq!(
                xs(movement.coalesced()),
                [11.0, 12.0],
                "the history without the touch itself"
            );
            assert_eq!(movement.current().position.get().x, 13.0);
            assert_eq!(xs(movement.predicted()), [15.0]);

            let alone = assemble_move(
                &mut contacts,
                &mut batch,
                &pencil(ReadingAction::Move, 16, 16.0),
                [pencil(ReadingAction::Move, 16, 16.0)],
                [],
            )
            .into_vec();
            let [input] = alone.as_slice() else {
                panic!("one move")
            };
            let Some(PointerEvent::Move(movement)) = input.as_pointer() else {
                panic!("a move")
            };
            assert!(
                movement.coalesced().is_empty() && movement.predicted().is_empty(),
                "a move UIKit coalesced nothing into carries only itself"
            );
        }
    }
}

#[cfg(target_os = "macos")]
pub(crate) mod macos {
    //! The macOS input: the mouse, trackpad and keyboard events each window's
    //! content view (the owner's `content_view`) hands its input, translated
    //! into the owned pointer vocabulary (`events`). A left press on a move
    //! area of a title bar the application draws moves the window instead
    //! (`title_bar`).

    use std::cell::{Cell, RefCell};

    use flui_platform::input::regions::InputRegion;
    use objc2_app_kit::{NSEvent, NSEventType};

    use crate::input::apple::title_bar::{self, DoubleClick, Press};
    use crate::input::regions::ProjectedInputRegions;
    use crate::owner::apple::macos::content_view::{ContentView, ViewInput};
    use events::MacInputState;

    /// The input of one content view: its pointer contacts, its trackpad
    /// gesture session and its scrolling, the window's chrome regions a
    /// left press is answered from, and whether the window holds the pointer
    /// locked, made with the view and dropped with it.
    #[derive(Default)]
    pub(crate) struct ViewInputs {
        state: RefCell<MacInputState>,
        chrome: RefCell<ChromeRegions>,
        /// Set by the window while it holds the pointer locked: the mouse's
        /// motion is then raw motion, and no move is delivered.
        locked: Cell<bool>,
        /// The press `acceptsFirstMouse:` last delivered as a first click.
        first_click: title_bar::FirstClickTicket,
    }

    /// The window's input regions in device pixels, and the scale they were
    /// projected at, which a press is projected at too.
    #[derive(Default)]
    struct ChromeRegions {
        projected: ProjectedInputRegions,
        scale: flui_foundation::geometry::DevicePixelRatio,
    }

    /// Whether `event` is a button press, of any button: the events
    /// `acceptsFirstMouse:` is asked about, and the only ones whose
    /// `eventNumber` AppKit defines.
    fn is_press(event: &NSEvent) -> bool {
        let kind = event.r#type();
        kind == NSEventType::LeftMouseDown
            || kind == NSEventType::RightMouseDown
            || kind == NSEventType::OtherMouseDown
    }

    /// Which press `event` is; `None` for any other event, whose
    /// `eventNumber` AppKit leaves undefined (and may raise for).
    fn press_stamp(event: &NSEvent) -> Option<title_bar::PressStamp> {
        is_press(event).then(|| title_bar::PressStamp::new(event.eventNumber(), event.timestamp()))
    }

    impl ViewInputs {
        /// How the view reads `event` if it is a press, of any button, every
        /// value read from AppKit before the regions are borrowed: no borrow
        /// is held across a message. `None` for any other event: the view
        /// hears every mouse event through here, the tracking area's
        /// `mouseEntered:` and `mouseExited:` too, and AppKit raises
        /// `NSInternalInconsistencyException` for `clickCount` on those.
        fn press_reading(
            view: &ContentView<'_>,
            event: &NSEvent,
        ) -> Option<title_bar::PressReading> {
            if !is_press(event) {
                return None;
            }
            let location = event.locationInWindow();
            Some(title_bar::PressReading {
                left: event.r#type() == NSEventType::LeftMouseDown,
                x: location.x,
                y: view.height() - location.y,
                click_count: event.clickCount(),
            })
        }

        /// What `event` does: a left press on a move area of a title bar the
        /// application draws moves the window, and reaches nobody. Any other
        /// event reaches the application.
        fn title_bar_press(&self, view: &ContentView<'_>, event: &NSEvent) -> Press {
            let Some(reading) = Self::press_reading(view, event) else {
                return Press::App;
            };
            let chrome = self.chrome.borrow();
            title_bar::press_of(chrome.projected.sent(), chrome.scale.get(), reading)
        }
    }

    impl ViewInput for ViewInputs {
        fn event(&self, view: &ContentView<'_>, event: &NSEvent) {
            // A press spends the first-click ticket, whatever it does next.
            let first_click =
                press_stamp(event).is_some_and(|stamp| self.first_click.redeem(stamp));
            // Each AppKit call below runs with no borrow held: the drag runs a
            // tracking loop of its own, and the window's callbacks may re-enter.
            match self.title_bar_press(view, event) {
                Press::App => {}
                Press::Drag => return view.drag_window(event),
                Press::DoubleClick => {
                    let (action, minimize) = ContentView::title_bar_double_click_setting();
                    match title_bar::double_click(action.as_deref(), minimize) {
                        DoubleClick::Zoom => view.zoom_window(),
                        DoubleClick::Minimize => view.minimize_window(),
                        DoubleClick::Nothing => {}
                    }
                    return;
                }
            }
            let height = view.height();
            // Converted before anything is dispatched, with the borrow
            // released: a callback may re-enter the view.
            let inputs = self
                .state
                .borrow_mut()
                .convert(event, height, self.locked.get());
            for input in inputs {
                view.dispatch_input(if first_click {
                    marked_first_click(input)
                } else {
                    input
                });
            }
        }

        fn accepts_first_mouse(&self, view: &ContentView<'_>, event: &NSEvent) -> bool {
            // AppKit asks about presses; anything else only activates.
            let Some(reading) = Self::press_reading(view, event) else {
                return false;
            };
            let answer = {
                let chrome = self.chrome.borrow();
                title_bar::first_mouse(chrome.projected.sent(), chrome.scale.get(), reading)
            };
            // Read from AppKit only for a press it will deliver marked, with
            // the regions let go.
            if answer == title_bar::FirstMouse::Delivered
                && let Some(stamp) = press_stamp(event)
            {
                self.first_click.issue(stamp);
            }
            answer.delivers()
        }

        fn set_input_regions(
            &self,
            regions: &[InputRegion],
            scale: flui_foundation::geometry::DevicePixelRatio,
        ) {
            // A press reads the projection; nothing is handed to AppKit.
            let _changed = ProjectedInputRegions::update_in(
                &self.chrome,
                |chrome| &mut chrome.projected,
                regions,
                scale,
                None,
            );
            self.chrome.borrow_mut().scale = scale;
        }

        fn set_pointer_locked(&self, locked: bool) {
            self.locked.set(locked);
        }
    }

    /// `input` with its press marked as the click that brought the window
    /// forward; anything but a press unchanged.
    fn marked_first_click(input: flui_platform::PlatformInput) -> flui_platform::PlatformInput {
        use flui_platform::PlatformInput;
        use flui_platform::input::pointer::PointerEvent;
        match input {
            PlatformInput::Pointer(PointerEvent::Down(press)) => {
                PlatformInput::Pointer(PointerEvent::Down(press.with_first_click()))
            }
            other => other,
        }
    }

    /// The input position of the macOS table: the loop answers it.
    impl crate::host::Input<crate::owner::apple::MacOSLoop> for crate::owner::apple::MacOSLoop {
        fn keyboard_layout(_: &Self) -> String {
            // The host does not read AppKit's input source: the layout is unknown.
            String::new()
        }

        fn on_keyboard_layout_change(_: &Self, callback: Box<dyn FnMut()>) {
            // No layout is read, so no change is ever reported.
            drop(callback);
        }
    }

    mod events {
        //! AppKit input translated into the owned pointer vocabulary.
        //!
        //! Each `NSEvent` is copied into a plain [`NativeReading`] and assembled by
        //! the shared [`pointer_assembly`](crate::input::assembly): mouse
        //! chords belong to the receiving view; trackpad magnify and rotate components
        //! share one cumulative session. Two-finger scroll remains scroll, retaining
        //! the native finger/momentum phase and delta precision; fingers resting
        //! before it are a touchpad hold (`resting`).

        use std::num::{NonZeroU8, NonZeroU64};
        use std::time::Duration;

        use flui_platform::EventTime;
        use flui_platform::input::keyboard::{
            Key, KeyEvent, KeyPress, KeyState, Modifiers, NamedKey,
        };
        use flui_platform::input::pointer::{
            MotionAcceleration, MotionDelta, PanZoomEvent, PenTool, PointerButton, PointerButtons,
            PointerEvent, PointerId, PointerKind, PointerPosition, PointerRole, PointerSource,
            ScrollEvent, ScrollInversion, ScrollPhase, SmartZoomEvent,
        };
        use objc2_app_kit::{
            NSEvent, NSEventModifierFlags, NSEventPhase, NSEventSubtype, NSEventType,
            NSPointingDeviceType,
        };
        use objc2_foundation::NSProcessInfo;

        use crate::input::apple::resting::FingerPhase;
        use crate::input::apple::tablet::{PointingDeviceKind, ProximityChange, TabletState};

        use crate::input::assembly::{
            ClockChoice, ContactRegistry, DecodeError, GestureComponent, GestureDelta,
            GesturePhase, GestureReading, NativeCancel, NativeClock, NativeContact, NativeReading,
            NativeSurface, NativeTime, RawSensors, ReadingAction, ReadingTime, ScrollPhases,
            ScrollReading, decode,
        };
        use flui_platform::PlatformInput;

        /// The view's cursor.
        const MOUSE: NativeContact = NativeContact(0);
        /// The view's trackpad gesture session.
        const GESTURE: NativeContact = NativeContact(1);
        /// Fingers resting on the trackpad.
        const HOLD: NativeContact = NativeContact(2);
        /// The active tablet stylus.
        const PEN: NativeContact = NativeContact(3);

        /// Owner-local AppKit input state, committed before callbacks run.
        pub(super) struct MacInputState {
            contacts: ContactRegistry,
            scrolling: ScrollPhases,
            resting: crate::input::apple::resting::RestingFingers,
            force: crate::input::apple::force::ForceClick,
            tablet: TabletState,
            /// Keys held down whose key code names no code, with the key each
            /// was pressed as.
            pressed_as: crate::input::keys::PressedAs<u16>,
        }

        impl Default for MacInputState {
            fn default() -> Self {
                // The uptime and the epoch are read back to back: AppKit timestamps
                // and `Instant` both count the same monotonic uptime.
                let uptime = NSProcessInfo::processInfo().systemUptime();
                let clock = NativeClock::new(
                    EventTime::from_nanos(crate::input::event_timestamp_ns()),
                    Duration::try_from_secs_f64(uptime).unwrap_or_default(),
                    None,
                );
                Self {
                    contacts: ContactRegistry::new(clock).with_reserved_contact(MOUSE),
                    scrolling: ScrollPhases::default(),
                    resting: crate::input::apple::resting::RestingFingers::default(),
                    force: crate::input::apple::force::ForceClick::default(),
                    tablet: TabletState::default(),
                    pressed_as: crate::input::keys::PressedAs::default(),
                }
            }
        }

        impl MacInputState {
            /// What `event`, delivered to a view `view_height` points tall,
            /// carries; while its window holds the pointer `locked`, a mouse
            /// move or drag carries the mouse's motion instead.
            pub(super) fn convert(
                &mut self,
                event: &NSEvent,
                view_height: f64,
                locked: bool,
            ) -> Vec<PlatformInput> {
                let reading_time =
                    ReadingTime::coarse(NativeTime::UptimeSeconds(event.timestamp()));
                let time = self
                    .contacts
                    .clock()
                    .stamp(reading_time, ClockChoice::Coarse)
                    .unwrap_or_else(|| EventTime::from_nanos(crate::input::event_timestamp_ns()));
                let event_type = event.r#type();
                if event_type == NSEventType::KeyDown || event_type == NSEventType::KeyUp {
                    let key_code = event.keyCode();
                    let code = crate::input::apple::keys::keycode_to_code(key_code);
                    let key = KeyEvent::new(
                        if event_type == NSEventType::KeyDown && event.isARepeat() {
                            KeyState::Down(KeyPress::AutoRepeat)
                        } else if event_type == NSEventType::KeyDown {
                            KeyState::Down(KeyPress::First)
                        } else {
                            KeyState::Up
                        },
                        extract_key(event, key_code),
                        code,
                        time,
                    )
                    .with_location(crate::input::keys::location_for_code(code))
                    .with_modifiers(extract_modifiers(event));
                    return vec![PlatformInput::Keyboard(
                        self.pressed_as.settle(Some(key_code), key),
                    )];
                }
                if event_type == NSEventType::FlagsChanged {
                    let key_code = event.keyCode();
                    let Some(down) = crate::input::apple::keys::modifier_down(
                        key_code,
                        event.modifierFlags().bits(),
                    ) else {
                        return Vec::new();
                    };
                    let Some(key) = crate::input::apple::keys::keycode_to_key(key_code) else {
                        return Vec::new();
                    };
                    let code = crate::input::apple::keys::keycode_to_code(key_code);
                    return vec![PlatformInput::Keyboard(
                        KeyEvent::new(
                            if down {
                                KeyState::Down(KeyPress::First)
                            } else {
                                KeyState::Up
                            },
                            key,
                            code,
                            time,
                        )
                        .with_location(crate::input::keys::location_for_code(code))
                        .with_modifiers(extract_modifiers(event)),
                    )];
                }
                if locked {
                    if matches!(
                        event_type,
                        NSEventType::MouseMoved
                            | NSEventType::LeftMouseDragged
                            | NSEventType::RightMouseDragged
                            | NSEventType::OtherMouseDragged
                    ) {
                        return self.locked_motion(event, reading_time);
                    }
                    if event_type == NSEventType::Pressure {
                        // The click's pressure stage still moves on; the move
                        // a pressure event carries is no move while locked.
                        let _pressure = self.force.pressure_event(event.stage(), event.pressure());
                        return Vec::new();
                    }
                }
                let modifiers = extract_modifiers(event);
                let location = event.locationInWindow();
                let (x, y) = (location.x, view_height - location.y);
                let placed = |reading: NativeReading| {
                    if x.is_finite() && y.is_finite() {
                        reading.at_logical(x, y)
                    } else {
                        reading
                    }
                };
                let mouse = |action| {
                    placed(
                        NativeReading::new(MOUSE, PointerKind::Mouse, action, reading_time)
                            .with_primary(true)
                            .with_modifiers(modifiers),
                    )
                };
                let pen_reading = |action, tool: PenTool, with_sensors: bool| {
                    let reading = placed(
                        NativeReading::new(PEN, PointerKind::Pen { tool }, action, reading_time)
                            .with_primary(true)
                            .with_modifiers(modifiers),
                    );
                    if with_sensors {
                        let tilt = event.tilt();
                        reading.with_sensors(crate::input::apple::tablet::sensors(
                            event.pressure(),
                            event.tangentialPressure(),
                            tilt.x,
                            tilt.y,
                            event.rotation(),
                        ))
                    } else {
                        reading
                    }
                };
                let is_mouse_like = matches!(
                    event_type,
                    NSEventType::LeftMouseDown
                        | NSEventType::RightMouseDown
                        | NSEventType::OtherMouseDown
                        | NSEventType::LeftMouseUp
                        | NSEventType::RightMouseUp
                        | NSEventType::OtherMouseUp
                        | NSEventType::MouseMoved
                        | NSEventType::LeftMouseDragged
                        | NSEventType::RightMouseDragged
                        | NSEventType::OtherMouseDragged
                );
                let is_tablet_proximity = event_type == NSEventType::TabletProximity
                    || (is_mouse_like && event.subtype() == NSEventSubtype::TabletProximity);
                if is_tablet_proximity {
                    let kind = match event.pointingDeviceType() {
                        NSPointingDeviceType::Pen => PointingDeviceKind::Pen,
                        NSPointingDeviceType::Eraser => PointingDeviceKind::Eraser,
                        _ => PointingDeviceKind::Other,
                    };
                    let change = self.tablet.proximity(
                        event.isEnteringProximity(),
                        event.pointingDeviceID(),
                        kind,
                    );
                    let reading = match change {
                        ProximityChange::Entered(tool) => {
                            pen_reading(ReadingAction::Enter, tool, false)
                        }
                        ProximityChange::Left(tool) => {
                            pen_reading(ReadingAction::Leave, tool, false)
                        }
                        ProximityChange::Unchanged => return Vec::new(),
                    };
                    return decode(&mut self.contacts, &reading)
                        .unwrap_or_else(DecodeError::into_inputs)
                        .into_vec();
                }
                if event_type == NSEventType::TabletPoint {
                    let tool = self.tablet.active_tool().unwrap_or(PenTool::Tip);
                    let reading = pen_reading(ReadingAction::Move, tool, true);
                    return decode(&mut self.contacts, &reading)
                        .unwrap_or_else(DecodeError::into_inputs)
                        .into_vec();
                }
                let is_tablet_point =
                    is_mouse_like && event.subtype() == NSEventSubtype::TabletPoint;
                let active_pen =
                    is_tablet_point.then(|| self.tablet.active_tool().unwrap_or(PenTool::Tip));
                let pointer_reading = |action| match active_pen {
                    Some(tool) => pen_reading(action, tool, true),
                    None => mouse(action),
                };
                let reading = if event_type == NSEventType::MouseEntered {
                    mouse(ReadingAction::Enter)
                } else if event_type == NSEventType::MouseExited {
                    mouse(ReadingAction::Leave)
                } else if event_type == NSEventType::MouseCancelled {
                    mouse(ReadingAction::Cancel(NativeCancel::Platform))
                } else if matches!(
                    event_type,
                    NSEventType::LeftMouseDown
                        | NSEventType::RightMouseDown
                        | NSEventType::OtherMouseDown
                ) {
                    let Some(button) = mouse_button(event.buttonNumber()) else {
                        return Vec::new();
                    };
                    self.force.reset();
                    let mut press = pointer_reading(ReadingAction::Press(button));
                    if let Ok(count) = u8::try_from(event.clickCount())
                        && let Some(count) = NonZeroU8::new(count)
                    {
                        press = press.with_click_count(count);
                    }
                    press
                } else if matches!(
                    event_type,
                    NSEventType::LeftMouseUp
                        | NSEventType::RightMouseUp
                        | NSEventType::OtherMouseUp
                ) {
                    let Some(button) = mouse_button(event.buttonNumber()) else {
                        return Vec::new();
                    };
                    self.force.reset();
                    pointer_reading(ReadingAction::Release(button))
                } else if event_type == NSEventType::MouseMoved {
                    // AppKit sends a plain move only while no button is held
                    // (a held one makes it a drag), so the move itself says
                    // the set is empty, as of the event: a release lost while
                    // focus was elsewhere ends the press here instead of
                    // swallowing the next one.
                    pointer_reading(ReadingAction::Move).with_buttons(PointerButtons::NONE)
                } else if matches!(
                    event_type,
                    NSEventType::LeftMouseDragged
                        | NSEventType::RightMouseDragged
                        | NSEventType::OtherMouseDragged
                        | NSEventType::Pressure
                ) {
                    if let Some(tool) = active_pen {
                        pen_reading(ReadingAction::Move, tool, true)
                    } else {
                        // AppKit pressure stages have separate normalized curves: the
                        // click keeps its first stage's reading, carried onto the drags
                        // between pressure events (`force`).
                        let pressure = if event_type == NSEventType::Pressure {
                            self.force.pressure_event(event.stage(), event.pressure())
                        } else {
                            self.force.drag()
                        };
                        mouse(ReadingAction::Move).with_sensors(RawSensors {
                            pressure,
                            ..RawSensors::default()
                        })
                    }
                } else if event_type == NSEventType::SmartMagnify {
                    let Ok(position) =
                        PointerPosition::try_new(flui_foundation::geometry::Point::new(x, y))
                    else {
                        return Vec::new();
                    };
                    let pointer = self
                        .contacts
                        .pointer(NativeSurface::default(), None, GESTURE)
                        .unwrap_or_else(mouse_info);
                    return vec![PlatformInput::Pointer(PointerEvent::SmartZoom(
                        SmartZoomEvent::new(pointer, time, position).with_modifiers(modifiers),
                    ))];
                } else if event_type == NSEventType::ScrollWheel {
                    return self.scroll(event, (time, reading_time), x, y, modifiers);
                } else if let Some((component, delta)) = gesture_component(event, event_type) {
                    let phase = if event_type == NSEventType::BeginGesture {
                        NSEventPhase::Began
                    } else if event_type == NSEventType::EndGesture {
                        NSEventPhase::Ended
                    } else {
                        event.phase()
                    };
                    return self
                        .gesture(component, phase, delta, (x, y), reading_time, modifiers)
                        .into_iter()
                        .map(|event| PlatformInput::Pointer(PointerEvent::PanZoom(event)))
                        .collect();
                } else {
                    return Vec::new();
                };
                decode(&mut self.contacts, &reading)
                    .unwrap_or_else(DecodeError::into_inputs)
                    .into_vec()
            }

            /// A mouse move or drag while the window holds the pointer
            /// locked: the event's deltas, which AppKit reports after the
            /// user's pointer speed and acceleration, in points, right and
            /// down positive, as the locked pointer's motion at the place it
            /// rests. A motion of nothing delivers nothing.
            fn locked_motion(&self, event: &NSEvent, time: ReadingTime) -> Vec<PlatformInput> {
                let (dx, dy) = (event.deltaX(), event.deltaY());
                if dx == 0.0 && dy == 0.0 {
                    return Vec::new();
                }
                let Ok(delta) = MotionDelta::try_new(dx, dy) else {
                    return Vec::new();
                };
                self.contacts
                    .raw_motion(
                        NativeSurface::default(),
                        None,
                        MOUSE,
                        time,
                        delta,
                        MotionAcceleration::System,
                    )
                    .into_iter()
                    .collect()
            }

            fn scroll(
                &mut self,
                event: &NSEvent,
                (time, reading_time): (EventTime, ReadingTime),
                x: f64,
                y: f64,
                modifiers: Modifiers,
            ) -> Vec<PlatformInput> {
                let Ok(position) =
                    PointerPosition::try_new(flui_foundation::geometry::Point::new(x, y))
                else {
                    return Vec::new();
                };
                let pointer = self
                    .contacts
                    .pointer(NativeSurface::default(), None, MOUSE)
                    .unwrap_or_else(mouse_info);
                let precise = event.hasPreciseScrollingDeltas();
                let (delta, precision) = crate::input::apple::wheel::step(
                    precise,
                    event.scrollingDeltaX(),
                    event.scrollingDeltaY(),
                );
                // The deltas are already in content terms; natural scrolling
                // is AppKit's own reversal of the device's direction.
                let inversion = if event.isDirectionInvertedFromDevice() {
                    ScrollInversion::InvertedFromDevice
                } else {
                    ScrollInversion::FromDevice
                };
                let mut scroll = ScrollEvent::new(pointer, time, position, delta)
                    .with_modifiers(modifiers)
                    .with_precision(precision)
                    .with_inversion(inversion);
                let (phase, momentum) = (event.phase(), event.momentumPhase());
                // Fingers that come to rest begin a hold, which stops a fling
                // in progress as the platform's own momentum would stop.
                let fingers = if phase == NSEventPhase::MayBegin {
                    FingerPhase::MayBegin
                } else if phase == NSEventPhase::Began {
                    FingerPhase::Began
                } else if phase == NSEventPhase::Cancelled {
                    FingerPhase::Cancelled
                } else {
                    FingerPhase::Other
                };
                let step = self.resting.step(fingers, momentum != NSEventPhase::None);
                let mut out = Vec::new();
                if let Some(hold) = step.hold {
                    let reading = NativeReading::new(
                        HOLD,
                        PointerKind::Trackpad,
                        ReadingAction::Hold(hold),
                        reading_time,
                    )
                    .with_primary(true)
                    .with_modifiers(modifiers)
                    .at_logical(x, y);
                    out.extend(
                        decode(&mut self.contacts, &reading)
                            .unwrap_or_else(DecodeError::into_inputs),
                    );
                }
                if step.consumed {
                    return out;
                }
                match scroll_phase(&mut self.scrolling, phase, momentum, precise) {
                    Some(phase) => scroll = scroll.with_phase(phase),
                    // A phased event the grammar declines (a cancel of a
                    // gesture that never began) moved nothing: it is no wheel
                    // tick either.
                    None if phase != NSEventPhase::None || momentum != NSEventPhase::None => {
                        return out;
                    }
                    None => {}
                }
                out.push(PlatformInput::Pointer(PointerEvent::Scroll(scroll)));
                out
            }

            /// One trackpad gesture component at view point `(x, y)`; a non-finite
            /// point keeps the gesture's last one.
            fn gesture(
                &mut self,
                component: GestureComponent,
                phase: NSEventPhase,
                delta: GestureDelta,
                (x, y): (f64, f64),
                time: ReadingTime,
                modifiers: Modifiers,
            ) -> Vec<PanZoomEvent> {
                let phase = if phase.contains(NSEventPhase::Cancelled) {
                    GesturePhase::Cancelled
                } else if phase.contains(NSEventPhase::Began) {
                    GesturePhase::Began
                } else if phase.contains(NSEventPhase::Ended) {
                    GesturePhase::Ended
                } else {
                    GesturePhase::Changed
                };
                let mut reading = NativeReading::new(
                    GESTURE,
                    PointerKind::Trackpad,
                    ReadingAction::Gesture(GestureReading {
                        component,
                        phase,
                        delta,
                        with_next: false,
                    }),
                    time,
                )
                .with_primary(true)
                .with_modifiers(modifiers);
                if x.is_finite() && y.is_finite() {
                    reading = reading.at_logical(x, y);
                }
                decode(&mut self.contacts, &reading)
                    .unwrap_or_else(DecodeError::into_inputs)
                    .into_iter()
                    .filter_map(|input| match input {
                        PlatformInput::Pointer(PointerEvent::PanZoom(event)) => Some(event),
                        _ => None,
                    })
                    .collect()
            }
        }

        /// The gesture component an AppKit gesture event reports, with its change.
        fn gesture_component(
            event: &NSEvent,
            event_type: NSEventType,
        ) -> Option<(GestureComponent, GestureDelta)> {
            if event_type == NSEventType::BeginGesture || event_type == NSEventType::EndGesture {
                Some((GestureComponent::Session, GestureDelta::None))
            } else if event_type == NSEventType::Magnify {
                Some((
                    GestureComponent::Scale,
                    GestureDelta::Scale(1.0 + event.magnification()),
                ))
            } else if event_type == NSEventType::Rotate {
                // AppKit reports counterclockwise degrees; owned rotation is clockwise radians.
                Some((
                    GestureComponent::Rotation,
                    GestureDelta::Rotation(-f64::from(event.rotation()).to_radians()),
                ))
            } else {
                None
            }
        }

        fn mouse_info() -> PointerSource {
            PointerSource::new(PointerId::new(NonZeroU64::MIN), PointerKind::Mouse)
                .with_role(PointerRole::Primary)
        }

        fn mouse_button(number: isize) -> Option<PointerButton> {
            // Native numbers are zero-based; FLUI reserves six for the pen eraser tool.
            let number = match number {
                0..=4 => number + 1,
                5..=30 => number + 2,
                _ => return None,
            };
            PointerButton::try_from(u8::try_from(number).ok()?).ok()
        }

        /// An AppKit phase as the shared grammar's plain phase; `None` for
        /// `MayBegin` and no phase.
        fn native_phase(phase: NSEventPhase) -> Option<GesturePhase> {
            if phase.contains(NSEventPhase::Cancelled) {
                Some(GesturePhase::Cancelled)
            } else if phase.contains(NSEventPhase::Ended) {
                Some(GesturePhase::Ended)
            } else if phase.contains(NSEventPhase::Began) {
                Some(GesturePhase::Began)
            } else if phase.contains(NSEventPhase::Changed)
                || phase.contains(NSEventPhase::Stationary)
            {
                Some(GesturePhase::Changed)
            } else {
                None
            }
        }

        /// The owned phase of an AppKit scroll through the shared grammar
        /// (ADR-0217 §4): a two-finger pan is a phased scroll, momentum is
        /// `Momentum*`.
        fn scroll_phase(
            phases: &mut ScrollPhases,
            phase: NSEventPhase,
            momentum: NSEventPhase,
            precise: bool,
        ) -> Option<ScrollPhase> {
            let reading = ScrollReading {
                fingers: native_phase(phase),
                momentum: native_phase(momentum),
                precise,
            };
            phases.phase(NativeSurface::default(), None, reading)
        }

        fn extract_key(event: &NSEvent, key_code: u16) -> Key {
            // Check for special keys via key code first.
            if let Some(special_key) = crate::input::apple::keys::keycode_to_key(key_code) {
                return special_key;
            }

            // `characters` is `None` only when the event has no character mapping;
            // objc2 models the NSString as retained, so there is no null to test.
            let Some(chars) = event.characters() else {
                return Key::Named(NamedKey::Unidentified);
            };

            let chars = chars.to_string();
            let ignoring = event
                .charactersIgnoringModifiers()
                .map_or_default(|ignoring| ignoring.to_string());
            let control = event
                .modifierFlags()
                .contains(NSEventModifierFlags::Control);
            let typed = crate::input::apple::keys::typed_text(&chars, &ignoring, control);
            if typed.is_empty() {
                return Key::Named(NamedKey::Unidentified);
            }
            Key::character(typed)
        }

        /// Extract modifiers from NSEvent
        ///
        /// # Safety
        ///
        /// `ns_event` must be a valid, live `NSEvent*`.
        fn extract_modifiers(event: &NSEvent) -> Modifiers {
            let flags = event.modifierFlags();

            let mut modifiers = Modifiers::NONE;
            if flags.contains(NSEventModifierFlags::Shift) {
                modifiers |= Modifiers::SHIFT;
            }
            if flags.contains(NSEventModifierFlags::Control) {
                modifiers |= Modifiers::CONTROL;
            }
            if flags.contains(NSEventModifierFlags::Option) {
                modifiers |= Modifiers::ALT;
            }
            if flags.contains(NSEventModifierFlags::Command) {
                modifiers |= Modifiers::META; // Command = Meta
            }
            modifiers
        }

        #[cfg(test)]
        mod tests {
            use super::*;

            #[test]
            fn native_scroll_phases_preserve_momentum_and_unphased_wheels() {
                for (phase, momentum, expected) in [
                    (NSEventPhase::None, NSEventPhase::None, None),
                    (NSEventPhase::MayBegin, NSEventPhase::None, None),
                    (
                        NSEventPhase::Began,
                        NSEventPhase::None,
                        Some(ScrollPhase::Began),
                    ),
                    (
                        NSEventPhase::Changed,
                        NSEventPhase::None,
                        Some(ScrollPhase::Changed),
                    ),
                    (
                        NSEventPhase::Ended,
                        NSEventPhase::None,
                        Some(ScrollPhase::Ended),
                    ),
                    (NSEventPhase::Cancelled, NSEventPhase::None, None),
                    (
                        NSEventPhase::None,
                        NSEventPhase::Began,
                        Some(ScrollPhase::MomentumBegan),
                    ),
                    (
                        NSEventPhase::None,
                        NSEventPhase::Changed,
                        Some(ScrollPhase::MomentumChanged),
                    ),
                    (
                        NSEventPhase::Ended,
                        NSEventPhase::Ended,
                        Some(ScrollPhase::MomentumEnded),
                    ),
                ] {
                    assert_eq!(
                        scroll_phase(&mut ScrollPhases::default(), phase, momentum, true),
                        expected
                    );
                }
            }

            #[test]
            fn native_pinch_and_rotation_share_one_cumulative_gesture() {
                use GestureComponent::{Rotation, Scale, Session};
                use flui_platform::input::pointer::PanZoomPhase;
                let mut state = MacInputState::default();
                let at = (10.25, 20.5);
                let time = ReadingTime::coarse(NativeTime::UptimeSeconds(1.0));
                let modifiers = Modifiers::NONE;
                let mut gesture = |component, phase, delta| {
                    state.gesture(component, phase, delta, at, time, modifiers)
                };
                assert_eq!(
                    gesture(Scale, NSEventPhase::Changed, GestureDelta::Scale(1.1)),
                    []
                );
                let first = gesture(Scale, NSEventPhase::Began, GestureDelta::Scale(1.1));
                assert_eq!(first.len(), 2);
                assert_eq!(first[0].phase, PanZoomPhase::Start);
                assert_eq!(
                    first[0].position.get(),
                    flui_foundation::geometry::Point::new(10.25, 20.5)
                );
                let id = first[0].pointer().id;
                let joined = gesture(
                    Rotation,
                    NSEventPhase::Began,
                    GestureDelta::Rotation(-std::f64::consts::FRAC_PI_6),
                );
                assert_eq!(joined.len(), 1);
                let PanZoomPhase::Update(transform) = joined[0].phase else {
                    panic!("update")
                };
                assert_eq!(joined[0].pointer().id, id);
                assert_eq!(transform.scale(), 1.1);
                assert_eq!(transform.rotation(), -std::f64::consts::FRAC_PI_6);
                let ended_component = gesture(Scale, NSEventPhase::Ended, GestureDelta::Scale(1.2));
                assert_eq!(ended_component.len(), 1);
                let last = gesture(
                    Rotation,
                    NSEventPhase::Ended,
                    GestureDelta::Rotation(-std::f64::consts::FRAC_PI_6),
                );
                assert_eq!(last.len(), 2);
                let PanZoomPhase::Update(transform) = last[0].phase else {
                    panic!("update")
                };
                assert!((transform.scale() - 1.32).abs() < 1e-12);
                assert_eq!(transform.rotation(), -std::f64::consts::FRAC_PI_3);
                assert_eq!(last[1].phase, PanZoomPhase::End);
                assert_eq!(last[1].pointer().id, id);
                let next = gesture(Scale, NSEventPhase::Began, GestureDelta::Scale(1.0));
                assert_ne!(next[0].pointer().id, id);
                let cancelled = gesture(
                    Scale,
                    NSEventPhase::Cancelled,
                    GestureDelta::Scale(f64::NAN),
                );
                assert_eq!(cancelled.len(), 1);
                assert_eq!(cancelled[0].phase, PanZoomPhase::Cancelled);
                assert_eq!(
                    gesture(Scale, NSEventPhase::Changed, GestureDelta::Scale(1.1)),
                    []
                );
                let outer = gesture(Session, NSEventPhase::Began, GestureDelta::None);
                assert_eq!(outer.len(), 1);
                let outer_id = outer[0].pointer().id;
                gesture(Scale, NSEventPhase::Began, GestureDelta::Scale(1.1));
                assert_eq!(
                    gesture(Scale, NSEventPhase::Ended, GestureDelta::Scale(1.0)),
                    []
                );
                let rotation = gesture(Rotation, NSEventPhase::Began, GestureDelta::Rotation(0.1));
                assert_eq!(rotation.len(), 1);
                assert_eq!(rotation[0].pointer().id, outer_id);
                gesture(Rotation, NSEventPhase::Ended, GestureDelta::None);
                let end = gesture(Session, NSEventPhase::Ended, GestureDelta::None);
                assert_eq!(end.len(), 1);
                assert_eq!(end[0].phase, PanZoomPhase::End);
                assert_eq!(end[0].pointer().id, outer_id);
            }
        }
    }
}

#[cfg(any(target_os = "ios", test))]
pub(crate) mod ios_keys {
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
            PressPhase, flags, hid, hid_usage_to_code, hid_usage_to_key,
            modifier_flags_to_modifiers, translate_press,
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
}

#[cfg(target_os = "ios")]
pub(crate) mod ios {
    //! UIKit touch and Pencil readings in the owned input vocabulary.
    //!
    //! Each `UITouch` is copied into a plain [`NativeReading`] and assembled by the
    //! shared [`pointer_assembly`](crate::input::assembly); touch identity
    //! and primary admission belong to the receiving view. UIKit reports force
    //! only for Pencil or a force-capable trait environment; unsupported force
    //! remains absent. Native timestamps keep their uptime on the process
    //! timeline.

    // A gesture recognizer's state is read through an Objective-C message,
    // which has no safe wrapper.
    #![expect(
        unsafe_code,
        reason = "a gesture recognizer's state is read through an Objective-C message, which has no safe wrapper"
    )]

    use std::num::NonZeroU64;
    use std::time::Duration;

    use flui_platform::EventTime;
    use flui_platform::input::pointer::{
        MotionAcceleration, MotionDelta, PenOrientation, PenTool, PointerButton, PointerEvent,
        PointerId, PointerKind, PointerPosition, PointerRole, PointerSource, ScrollEvent,
    };
    use objc2::{MainThreadMarker, msg_send, sel};
    use objc2_foundation::NSObjectProtocol;
    use objc2_foundation::NSProcessInfo;
    use objc2_ui_kit::{
        UIEvent, UIForceTouchCapability, UIGestureRecognizerState, UIHoverGestureRecognizer,
        UIPress, UITouch, UITouchType, UITraitEnvironment, UIView,
    };

    use crate::input::apple::indirect::IndirectGestures;
    use crate::input::assembly::{
        ClockChoice, ContactRegistry, DecodeError, GestureComponent, GestureDelta, GesturePhase,
        GestureReading, MoveBatch, NativeCancel, NativeClock, NativeContact, NativeReading,
        NativeSurface, NativeTime, PenAngles, RawSensors, ReadingAction, ReadingTime, ScrollPhases,
        ScrollReading, decode,
    };
    use crate::owner::apple::ios::{TouchPhase, TrackpadGesture, ViewTouches};
    use flui_platform::PlatformInput;

    /// The view's touches are its input's: each view keeps its own contacts.
    impl ViewTouches for TouchInputState {
        fn touch(
            &mut self,
            touch: &UITouch,
            phase: TouchPhase,
            event: Option<&UIEvent>,
        ) -> Vec<PlatformInput> {
            self.convert(touch, phase, event)
        }

        fn hover(
            &mut self,
            recognizer: &UIHoverGestureRecognizer,
            view: &UIView,
            stamp: Option<f64>,
        ) -> Vec<PlatformInput> {
            TouchInputState::hover(self, recognizer, view, stamp)
        }

        fn trackpad(
            &mut self,
            gesture: TrackpadGesture,
            state: isize,
            location: (f64, f64),
            stamp: Option<f64>,
        ) -> Vec<PlatformInput> {
            TouchInputState::trackpad(self, gesture, state, location, stamp)
        }

        /// GameController reports the mouse's own counts, before the
        /// system's pointer speed (the lock owner skips a motion of nothing,
        /// `pointer_lock::locked_delta`).
        fn locked_motion(&mut self, (dx, dy): (f64, f64)) -> Vec<PlatformInput> {
            let Ok(delta) = MotionDelta::try_new(dx, dy) else {
                return Vec::new();
            };
            self.contacts
                .raw_motion(
                    NativeSurface::default(),
                    None,
                    CURSOR,
                    ReadingTime::epoch(EventTime::from_nanos(crate::input::event_timestamp_ns())),
                    delta,
                    MotionAcceleration::None,
                )
                .into_iter()
                .collect()
        }

        fn press(
            &mut self,
            press: &UIPress,
            phase: crate::input::apple::ios_keys::PressPhase,
            mtm: MainThreadMarker,
        ) -> Vec<PlatformInput> {
            TouchInputState::press(self, press, phase, mtm)
        }
    }

    /// The primary Pencil: its hover and its contact are one contact, which keeps
    /// the reserved identity one.
    const PENCIL: NativeContact = NativeContact(0);
    /// The indirect pointer (a trackpad or mouse cursor): one contact for every
    /// `UITouch` UIKit makes for it.
    const CURSOR: NativeContact = NativeContact(1);
    /// The trackpad's pinch and rotation, one session. A touch's contact is
    /// its address, which is never 2.
    const TRACKPAD: NativeContact = NativeContact(2);

    /// Contacts admitted by one UIKit view; no address arithmetic mints identities.
    pub(crate) struct TouchInputState {
        contacts: ContactRegistry,
        /// The touch the primary Pencil's contact is, while its tip is down.
        pencil_touch: Option<usize>,
        /// The button the indirect pointer holds, from its press to its release.
        cursor_button: Option<PointerButton>,
        /// The trackpad's two-finger scrolls.
        scrolling: ScrollPhases,
        /// The last value each indirect gesture reported.
        indirect: IndirectGestures,
        /// The last translation the mouse wheel's recognizer reported.
        wheel: IndirectGestures,
        /// The coalesced and predicted samples of the move being assembled.
        batch: MoveBatch,
        /// Keys held down whose HID usage names no code, with the key each was
        /// pressed as.
        pressed_as: crate::input::keys::PressedAs<isize>,
    }

    impl Default for TouchInputState {
        fn default() -> Self {
            // The uptime and the epoch are read back to back: UIKit timestamps and
            // `Instant` both count the same monotonic uptime.
            let uptime = NSProcessInfo::processInfo().systemUptime();
            let clock = NativeClock::new(
                EventTime::from_nanos(crate::input::event_timestamp_ns()),
                Duration::try_from_secs_f64(uptime).unwrap_or_default(),
                None,
            );
            Self {
                contacts: ContactRegistry::new(clock).with_reserved_contact(PENCIL),
                pencil_touch: None,
                cursor_button: None,
                scrolling: ScrollPhases::default(),
                indirect: IndirectGestures::default(),
                wheel: IndirectGestures::default(),
                batch: MoveBatch::new(),
                pressed_as: crate::input::keys::PressedAs::default(),
            }
        }
    }

    impl TouchInputState {
        /// Translate a hardware keyboard `UIPress` into a `PlatformInput::Keyboard`.
        pub(crate) fn press(
            &mut self,
            press: &UIPress,
            phase: crate::input::apple::ios_keys::PressPhase,
            mtm: MainThreadMarker,
        ) -> Vec<PlatformInput> {
            let Some(key) = press.key(mtm) else {
                return Vec::new();
            };
            let reading_time = ReadingTime::coarse(NativeTime::UptimeSeconds(press.timestamp()));
            let time = self
                .contacts
                .clock()
                .stamp(reading_time, ClockChoice::Coarse)
                .unwrap_or_else(|| EventTime::from_nanos(crate::input::event_timestamp_ns()));
            let usage = key.keyCode().0;
            let characters = key.characters().to_string();
            let ignoring = key.charactersIgnoringModifiers().to_string();
            let modifier_bits = key.modifierFlags().0;
            let event = crate::input::apple::ios_keys::translate_press(
                phase,
                usage,
                &characters,
                &ignoring,
                modifier_bits,
                time,
                &mut self.pressed_as,
            );
            vec![PlatformInput::Keyboard(event)]
        }

        /// The recognizer is restricted to Stylus at registration; a mouse cannot
        /// acquire Pencil sensors through this path. `stamp` is the uptime of
        /// the event that drove the recognizer: the clock the Pencil's touches
        /// are stamped on, so its hover and its contact share one.
        pub(crate) fn hover(
            &mut self,
            recognizer: &UIHoverGestureRecognizer,
            view: &UIView,
            stamp: Option<f64>,
        ) -> Vec<PlatformInput> {
            if self.pencil_touch.is_some() {
                // Contact samples own this Pencil while its tip is down.
                return Vec::new();
            }
            // SAFETY: UIKit invokes this target with a live gesture recognizer;
            // `state` is its documented enum-valued getter (omitted by the bindings).
            let state: UIGestureRecognizerState = unsafe { msg_send![recognizer, state] };
            let time = match stamp {
                Some(uptime) => ReadingTime::coarse(NativeTime::UptimeSeconds(uptime)),
                None => {
                    ReadingTime::epoch(EventTime::from_nanos(crate::input::event_timestamp_ns()))
                }
            };
            let pencil = |action| {
                NativeReading::new(
                    PENCIL,
                    PointerKind::Pen { tool: PenTool::Tip },
                    action,
                    time,
                )
                .with_primary(true)
            };
            if state == UIGestureRecognizerState::Ended
                || state == UIGestureRecognizerState::Cancelled
                || state == UIGestureRecognizerState::Failed
            {
                return self.assemble(&pencil(ReadingAction::Leave));
            }
            if state != UIGestureRecognizerState::Began
                && state != UIGestureRecognizerState::Changed
            {
                return Vec::new();
            }
            let location = recognizer.locationInView(Some(view));
            let mut sensors = RawSensors::default();
            // Pencil hover angles were added after UIHoverGestureRecognizer itself.
            if recognizer.respondsToSelector(sel!(altitudeAngle))
                && recognizer.respondsToSelector(sel!(azimuthAngleInView:))
            {
                sensors.angles = pen_angles(
                    recognizer.altitudeAngle(),
                    recognizer.azimuthAngleInView(Some(view)),
                );
            }
            let moved = pencil(ReadingAction::Move)
                .at_logical(location.x, location.y)
                .with_sensors(sensors);
            let mut events = Vec::new();
            if state == UIGestureRecognizerState::Began {
                events.extend(self.assemble(&NativeReading {
                    action: ReadingAction::Enter,
                    ..moved
                }));
            }
            events.extend(self.assemble(&moved));
            events
        }

        /// An indirect gesture: a two-finger scroll is phased scroll, a pinch
        /// and a rotation are one trackpad session, and the cursor's hover
        /// enters, moves and leaves while no button is held.
        pub(crate) fn trackpad(
            &mut self,
            gesture: TrackpadGesture,
            state: isize,
            (x, y): (f64, f64),
            stamp: Option<f64>,
        ) -> Vec<PlatformInput> {
            let Some(phase) = crate::input::apple::indirect::phase(state) else {
                return Vec::new();
            };
            let reading_time = match stamp {
                Some(uptime) => ReadingTime::coarse(NativeTime::UptimeSeconds(uptime)),
                None => {
                    ReadingTime::epoch(EventTime::from_nanos(crate::input::event_timestamp_ns()))
                }
            };
            let placed = |reading: NativeReading| {
                if x.is_finite() && y.is_finite() {
                    reading.at_logical(x, y)
                } else {
                    reading
                }
            };
            let (component, delta) = match gesture {
                TrackpadGesture::Scroll { translation } => {
                    let (dx, dy) = self.indirect.translate(phase, translation);
                    return self.trackpad_scroll(true, phase, (dx, dy), (x, y), reading_time);
                }
                TrackpadGesture::Wheel { translation } => {
                    let (dx, dy) = self.wheel.translate(phase, translation);
                    return self.trackpad_scroll(false, phase, (dx, dy), (x, y), reading_time);
                }
                TrackpadGesture::Pinch { scale } => (
                    GestureComponent::Scale,
                    GestureDelta::Scale(self.indirect.scale(phase, scale)),
                ),
                TrackpadGesture::Rotation { radians } => (
                    GestureComponent::Rotation,
                    GestureDelta::Rotation(self.indirect.rotate(phase, radians)),
                ),
                TrackpadGesture::Hover => {
                    // A held button makes the cursor's moves the press's own.
                    if self.cursor_button.is_some() {
                        return Vec::new();
                    }
                    let cursor = |action| {
                        placed(
                            NativeReading::new(CURSOR, PointerKind::Mouse, action, reading_time)
                                .with_primary(true),
                        )
                    };
                    return match phase {
                        GesturePhase::Began => {
                            let mut events = self.assemble(&cursor(ReadingAction::Enter));
                            events.extend(self.assemble(&cursor(ReadingAction::Move)));
                            events
                        }
                        GesturePhase::Changed => self.assemble(&cursor(ReadingAction::Move)),
                        GesturePhase::Ended | GesturePhase::Cancelled => {
                            self.assemble(&cursor(ReadingAction::Leave))
                        }
                    };
                }
            };
            let reading = placed(
                NativeReading::new(
                    TRACKPAD,
                    PointerKind::Trackpad,
                    ReadingAction::Gesture(GestureReading {
                        component,
                        phase,
                        delta,
                        with_next: false,
                    }),
                    reading_time,
                )
                .with_primary(true),
            );
            self.assemble(&reading)
        }

        /// One step of a scroll, `delta` in view points the content moves:
        /// a trackpad's two fingers are precise and phased, a mouse wheel's
        /// notches are neither, so no notch opens a trackpad contact.
        fn trackpad_scroll(
            &mut self,
            precise: bool,
            phase: GesturePhase,
            (dx, dy): (f64, f64),
            (x, y): (f64, f64),
            reading_time: ReadingTime,
        ) -> Vec<PlatformInput> {
            let owned = if precise {
                let Some(owned) = self.scrolling.phase(
                    NativeSurface::default(),
                    None,
                    ScrollReading::fingers(phase, true),
                ) else {
                    return Vec::new();
                };
                Some(owned)
            } else {
                // A wheel's recognizer ends where its notches stop; the end
                // moves nothing.
                if !matches!(phase, GesturePhase::Began | GesturePhase::Changed) {
                    return Vec::new();
                }
                None
            };
            let Ok(position) =
                PointerPosition::try_new(flui_foundation::geometry::Point::new(x, y))
            else {
                return Vec::new();
            };
            let time = self
                .contacts
                .clock()
                .stamp(reading_time, ClockChoice::Coarse)
                .unwrap_or_else(|| EventTime::from_nanos(crate::input::event_timestamp_ns()));
            let pointer = self
                .contacts
                .pointer(NativeSurface::default(), None, CURSOR)
                .unwrap_or_else(|| {
                    PointerSource::new(PointerId::new(NonZeroU64::MIN), PointerKind::Mouse)
                        .with_role(PointerRole::Primary)
                });
            let (delta, precision) = if precise {
                crate::input::apple::wheel::step(true, dx, dy)
            } else {
                crate::input::apple::wheel::notched_points(dx, dy)
            };
            let scroll = ScrollEvent::new(pointer, time, position, delta).with_precision(precision);
            let scroll = match owned {
                Some(owned) => scroll.with_phase(owned),
                None => scroll,
            };
            vec![PlatformInput::Pointer(PointerEvent::Scroll(scroll))]
        }

        pub(crate) fn convert(
            &mut self,
            touch: &UITouch,
            phase: TouchPhase,
            event: Option<&UIEvent>,
        ) -> Vec<PlatformInput> {
            let address = std::ptr::from_ref(touch) as usize;
            let kind = pointer_kind(touch);
            let contact = if kind == PointerKind::Mouse {
                CURSOR
            } else if self.pencil_touch == Some(address)
                || (phase == TouchPhase::Down
                    && matches!(kind, PointerKind::Pen { .. })
                    && self.pencil_touch.is_none())
            {
                self.pencil_touch = Some(address);
                PENCIL
            } else {
                NativeContact(address as u64)
            };
            if contact == PENCIL && matches!(phase, TouchPhase::Up | TouchPhase::Cancel) {
                self.pencil_touch = None;
            }
            // An indirect press is the button its event names (iOS 13.4); a
            // finger or a Pencil is the primary one.
            let pressed = if contact == CURSOR {
                match phase {
                    TouchPhase::Down => {
                        let buttons = event
                            .filter(|event| event.respondsToSelector(sel!(buttonMask)))
                            .map_or(0, |event| event.buttonMask().0);
                        let button = crate::input::apple::indirect::button(buttons);
                        self.cursor_button = Some(button);
                        button
                    }
                    TouchPhase::Up | TouchPhase::Cancel => {
                        self.cursor_button.take().unwrap_or(PointerButton::PRIMARY)
                    }
                    TouchPhase::Move => PointerButton::PRIMARY,
                }
            } else {
                PointerButton::PRIMARY
            };
            let action = match phase {
                TouchPhase::Down => ReadingAction::Press(pressed),
                TouchPhase::Move => ReadingAction::Move,
                TouchPhase::Up => ReadingAction::Release(pressed),
                TouchPhase::Cancel => ReadingAction::Cancel(NativeCancel::Platform),
            };
            let view = touch.view();
            let has_force = matches!(kind, PointerKind::Pen { .. })
                || view.as_ref().is_some_and(|view| {
                    view.traitCollection().forceTouchCapability()
                        == UIForceTouchCapability::Available
                });
            let read = |sample: &UITouch, action| {
                touch_reading(sample, contact, kind, action, view.as_deref(), has_force)
            };
            let reading = read(touch, action);
            // A move carries the samples UIKit coalesced into it (a Pencil
            // reports at 240 Hz, the display takes fewer) and the ones it
            // predicts. The coalesced list ends with the touch itself.
            if let (TouchPhase::Move, Some(event)) = (phase, event) {
                let coalesced = event
                    .coalescedTouchesForTouch(touch)
                    .map_or_default(|samples| samples.to_vec());
                let predicted = event
                    .predictedTouchesForTouch(touch)
                    .map_or_default(|samples| samples.to_vec());
                return crate::input::apple::samples::assemble_move(
                    &mut self.contacts,
                    &mut self.batch,
                    &reading,
                    coalesced
                        .iter()
                        .map(|sample| read(sample, ReadingAction::Move)),
                    predicted
                        .iter()
                        .map(|sample| read(sample, ReadingAction::Move)),
                )
                .into_vec();
            }
            self.assemble(&reading)
        }

        fn assemble(&mut self, reading: &NativeReading) -> Vec<PlatformInput> {
            decode(&mut self.contacts, reading)
                .unwrap_or_else(DecodeError::into_inputs)
                .into_vec()
        }
    }

    /// One UIKit sample of `contact` as a reading: its location in `view`,
    /// its force where `has_force`, its radius and a Pencil's angles, on its
    /// hardware uptime.
    fn touch_reading(
        touch: &UITouch,
        contact: NativeContact,
        kind: PointerKind,
        action: ReadingAction,
        view: Option<&UIView>,
        has_force: bool,
    ) -> NativeReading {
        let location = touch.locationInView(view);
        let mut sensors = touch_sensors(
            has_force,
            touch.force(),
            touch.maximumPossibleForce(),
            touch.majorRadius(),
        );
        if matches!(kind, PointerKind::Pen { .. }) {
            sensors.angles = pen_angles(touch.altitudeAngle(), touch.azimuthAngleInView(view));
        }
        let reading = NativeReading::new(
            contact,
            kind,
            action,
            ReadingTime::coarse(NativeTime::UptimeSeconds(touch.timestamp())),
        )
        .at_logical(location.x, location.y)
        .with_sensors(sensors);
        if contact == PENCIL || contact == CURSOR {
            reading.with_primary(true)
        } else {
            reading
        }
    }

    fn pointer_kind(touch: &UITouch) -> PointerKind {
        let kind = touch.r#type();
        if kind == UITouchType::Stylus {
            PointerKind::Pen { tool: PenTool::Tip }
        } else if kind == UITouchType::IndirectPointer {
            PointerKind::Mouse
        } else {
            PointerKind::Touch
        }
    }

    /// Pencil angles, kept only when UIKit reports a valid pair.
    fn pen_angles(altitude: f64, azimuth: f64) -> Option<PenAngles> {
        PenOrientation::try_new(altitude, azimuth)
            .is_ok()
            .then_some(PenAngles::Spherical {
                altitude: Some(altitude),
                azimuth: Some(azimuth),
            })
    }

    /// A touch's force, normalized by its maximum when the environment reports
    /// force, and its contact diameter in points when UIKit measures a radius.
    fn touch_sensors(has_force: bool, force: f64, maximum_force: f64, radius: f64) -> RawSensors {
        let normalized_force = force / maximum_force;
        RawSensors {
            pressure: (has_force
                && maximum_force.is_finite()
                && maximum_force > 0.0
                && (0.0..=1.0).contains(&normalized_force))
            .then_some(normalized_force),
            contact_size: (radius > 0.0 && radius.is_finite())
                .then_some((radius * 2.0, radius * 2.0)),
            ..RawSensors::default()
        }
    }

    /// The input position of the iOS table: the loop answers it.
    impl crate::host::Input<crate::owner::apple::IOSLoop> for crate::owner::apple::IOSLoop {
        fn keyboard_layout(_: &Self) -> String {
            // The host does not read the active keyboard: the layout is unknown.
            String::new()
        }

        fn on_keyboard_layout_change(_: &Self, callback: Box<dyn FnMut()>) {
            // No layout is read, so no change is ever reported.
            drop(callback);
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use flui_platform::input::pointer::{PointerEvent, Pressure};

        /// The Down a Pencil-less touch with `sensors` assembles into.
        fn down(sensors: RawSensors) -> flui_platform::input::pointer::PointerSample {
            let mut contacts = ContactRegistry::new(NativeClock::epoch_only());
            let reading = NativeReading::new(
                NativeContact(9),
                PointerKind::Touch,
                ReadingAction::Press(PointerButton::PRIMARY),
                ReadingTime::epoch(EventTime::from_nanos(10)),
            )
            .at_logical(1.25, 2.5)
            .with_sensors(sensors);
            decode(&mut contacts, &reading)
                .expect("valid touch")
                .iter()
                .find_map(|input| match input.as_pointer() {
                    Some(PointerEvent::Down(press)) => Some(press.sample),
                    _ => None,
                })
                .expect("down")
        }

        #[test]
        fn native_touch_readings_keep_sensor_presence_and_pen_angles() {
            for (has_force, force, maximum, expected) in [
                (false, 1.0, 1.0, None),
                (true, 0.0, 4.0, Some(0.0)),
                (true, 2.0, 4.0, Some(0.5)),
                (true, 2.0, 0.0, None),
                (true, f64::INFINITY, 4.0, None),
            ] {
                let sample = down(touch_sensors(has_force, force, maximum, 3.25));
                assert_eq!(sample.pressure.map(Pressure::get), expected);
                let extent = sample.contact_size.expect("reported radius");
                assert_eq!((extent.get().width, extent.get().height), (6.5, 6.5));
                assert_eq!(sample.orientation, None);
                assert_eq!(sample.tangential_pressure, None);
                assert_eq!(sample.twist, None);
            }
            let pen = down(RawSensors {
                angles: pen_angles(std::f64::consts::FRAC_PI_4, std::f64::consts::FRAC_PI_2),
                ..touch_sensors(true, 1.0, 4.0, 0.0)
            });
            let orientation = pen.orientation.expect("reported Pencil angles");
            assert_eq!(orientation.altitude(), Some(std::f64::consts::FRAC_PI_4));
            assert_eq!(orientation.azimuth(), Some(std::f64::consts::FRAC_PI_2));
            assert_eq!(pen.contact_size, None);
            assert_eq!(pen_angles(f64::NAN, 0.0), None);
        }
    }
}
