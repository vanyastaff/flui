//! What a key adds to the counts of a window's journal ([`Journal::counts`], [`Journal::typed`]):
//! the one rule the app counts by and a driver expects by.
//!
//! The counts say the same of one act on every platform, so they leave out what only some
//! platforms deliver. An X11 keymap presses Shift for a capital, macOS writes the text a key types
//! into the field with no key delivered, and it keeps the release of a key pressed with Command.
//!
//! [`Journal::counts`]: super::Journal::counts
//! [`Journal::typed`]: super::Journal::typed

/// What one press or release of a key adds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum KeyCount {
    /// Nothing: some platforms deliver it with the act and others do not.
    Nothing,
    /// One input of its kind.
    Key,
    /// A text of so many UTF-16 code units.
    Text(u64),
}

/// The keys that change what another types or does, held or toggled, by their W3C names. A lock key
/// is one: macOS tells a toggle as a press or a release, other platforms as both.
const MODIFIERS: [&str; 12] = [
    "Alt",
    "AltGraph",
    "CapsLock",
    "Control",
    "Fn",
    "FnLock",
    "Meta",
    "NumLock",
    "ScrollLock",
    "Shift",
    "Symbol",
    "SymbolLock",
];

/// A key as a count tells it apart. A text is told from a name by who says it, not by its letters:
/// macOS delivers a run of text to a window with no focused field as one key that types `Hello`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum CountedKey<'a> {
    /// A key with a W3C name (`Enter`, `F12`).
    Named(&'a str),
    /// A key that types this text.
    Types(&'a str),
}

impl<'a> CountedKey<'a> {
    /// The key the protocol names `key` ([`KeyAction`](super::KeyAction)): by its name, or by the one
    /// character it types.
    #[must_use]
    pub fn of_protocol(key: &'a str) -> Self {
        let is_name = key.len() > 1
            && key.starts_with(|first: char| first.is_ascii_uppercase())
            && key.bytes().all(|byte| byte.is_ascii_alphanumeric());
        if is_name {
            Self::Named(key)
        } else {
            Self::Types(key)
        }
    }
}

impl KeyCount {
    /// What a press of `key` adds: the text it types, a line break for Enter and a tab for Tab;
    /// itself when it types none or is a shortcut; nothing for a modifier.
    #[must_use]
    pub fn of_press(key: CountedKey<'_>, is_shortcut: bool) -> Self {
        match key {
            CountedKey::Named(name) if MODIFIERS.contains(&name) => Self::Nothing,
            _ if is_shortcut => Self::Key,
            CountedKey::Named("Enter" | "Tab") => Self::Text(1),
            CountedKey::Named(_) => Self::Key,
            CountedKey::Types(text) => Self::Text(text_units(text)),
        }
    }

    /// What a release of `key` adds: itself, for a named key, Enter and Tab included, and for a
    /// space, whose release is what presses a button; nothing for a modifier, for another key that
    /// types and for a shortcut.
    #[must_use]
    pub fn of_release(key: CountedKey<'_>, is_shortcut: bool) -> Self {
        let is_told = match key {
            CountedKey::Named(name) => !MODIFIERS.contains(&name),
            CountedKey::Types(text) => text == " ",
        };
        if is_told && !is_shortcut {
            Self::Key
        } else {
            Self::Nothing
        }
    }
}

/// How much text `text` counts as: its UTF-16 code units.
#[must_use]
pub fn text_units(text: &str) -> u64 {
    text.encode_utf16().fold(0, |units, _| units + 1)
}
