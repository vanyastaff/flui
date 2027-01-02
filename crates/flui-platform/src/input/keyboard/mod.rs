//! FLUI's keyboard event vocabulary (ADR-0089 §4, ADR-0143).
//!
//! A backend turns each native key message into one [`KeyEvent`]: what the key means under the
//! current layout ([`Key`]), which physical key it was ([`Code`], [`Location`]), the modifiers
//! reported active (including toggles), whether it is an auto-repeat and whether an input
//! method was composing. [`NamedKey`]
//! and [`Code`] are generated from the W3C value lists by `tests/key_vocabulary.rs`, so a key
//! the specification adds after the last regeneration arrives as `Unidentified`, a documented
//! loss rather than a silent one. Text input does not travel here: an input method edits the
//! focused field's [`TextStore`](crate::text::store::TextStore) (ADR-0090).

#[rustfmt::skip]
mod code;
mod modifiers;
#[rustfmt::skip]
mod named_key;

pub use code::Code;
pub use modifiers::Modifiers;
pub use named_key::NamedKey;

use flui_foundation::PressId;

use crate::EventTime;

/// What a key means under the active layout: the W3C `key` value.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Key {
    /// The key produces this text, never empty (usually one grapheme cluster; some layouts
    /// produce several characters for one key). Built through [`Key::character`], which reports
    /// a key that produces no text as [`NamedKey::Unidentified`].
    Character(KeyText),
    /// A key the W3C names, such as Enter or an arrow.
    Named(NamedKey),
    /// A dead key: it types nothing itself and changes what the next key types (the W3C
    /// `"Dead"` value). It carries the accent it leaves pending, as the layout prints it on the
    /// key (`´`, `^`, `¨`, not the combining mark), or `None` where the platform does not say.
    /// Its release reports the same value as its press.
    Dead(Option<char>),
}

impl Key {
    /// The key whose text is `text`, or [`NamedKey::Unidentified`] for an empty string.
    ///
    /// # Examples
    ///
    /// ```
    /// use flui_platform::input::keyboard::{Key, NamedKey};
    ///
    /// assert!(matches!(Key::character("é"), Key::Character(text) if text.as_str() == "é"));
    /// assert_eq!(Key::character(""), Key::Named(NamedKey::Unidentified));
    /// ```
    #[must_use]
    pub fn character(text: impl AsRef<str>) -> Self {
        let text = text.as_ref();
        if text.is_empty() {
            Self::Named(NamedKey::Unidentified)
        } else {
            Self::Character(KeyText::new(text))
        }
    }
}

const INLINE_KEY_TEXT_BYTES: usize = 22;

#[derive(Clone)]
enum KeyTextRepr {
    Inline {
        len: u8,
        buf: [u8; INLINE_KEY_TEXT_BYTES],
    },
    Heap(std::sync::Arc<str>),
}

/// The text a [`Key::Character`] produces: never empty, so the variant cannot be built with
/// an invalid payload. Only [`Key::character`] makes one:
///
/// `tests/compile_fail/a_character_key_is_never_empty.rs` pins the diagnostic (`tests/compile_fail.rs`).
#[derive(Clone)]
pub struct KeyText(KeyTextRepr);

const _: () = assert!(size_of::<KeyText>() <= 24);
#[cfg(target_pointer_width = "64")]
const _: () = assert!(size_of::<KeyText>() == 24);

impl KeyText {
    fn new(text: &str) -> Self {
        let bytes = text.as_bytes();
        if let Ok(len) = u8::try_from(bytes.len())
            && bytes.len() <= INLINE_KEY_TEXT_BYTES
        {
            let mut buf = [0_u8; INLINE_KEY_TEXT_BYTES];
            buf[..bytes.len()].copy_from_slice(bytes);
            Self(KeyTextRepr::Inline { len, buf })
        } else {
            Self(KeyTextRepr::Heap(std::sync::Arc::from(text)))
        }
    }

    /// The text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        match &self.0 {
            KeyTextRepr::Inline { len, buf } => std::str::from_utf8(&buf[..usize::from(*len)])
                .expect("BUG: KeyText inline bytes are valid UTF-8"),
            KeyTextRepr::Heap(text) => text,
        }
    }
}

impl core::fmt::Debug for KeyText {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_tuple("KeyText").field(&self.as_str()).finish()
    }
}

impl PartialEq for KeyText {
    fn eq(&self, other: &Self) -> bool {
        self.as_str() == other.as_str()
    }
}

impl Eq for KeyText {}

impl core::hash::Hash for KeyText {
    fn hash<H: core::hash::Hasher>(&self, state: &mut H) {
        self.as_str().hash(state);
    }
}

impl core::fmt::Display for KeyText {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl From<NamedKey> for Key {
    fn from(key: NamedKey) -> Self {
        Self::Named(key)
    }
}

/// Whether the key went down or came up, and what kind of key-down it was.
///
/// Only a key-down repeats or lacks a release, so a release carries neither: an auto-repeated
/// release cannot be built.
///
/// `tests/compile_fail/a_release_does_not_repeat.rs` pins the diagnostic (`tests/compile_fail.rs`).
///
/// A consumer that asks only whether the key is down matches `KeyState::Down(_)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[expect(clippy::exhaustive_enums, reason = "a key goes down or comes up")]
pub enum KeyState {
    /// The key went down: pressed, auto-repeated while held, or typed with no key to release.
    Down(KeyPress),
    /// The key was released.
    Up,
}

/// What kind of key-down a [`KeyState::Down`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a key-down is the first press, a repeat of it, or a press with no key behind it"
)]
pub enum KeyPress {
    /// The key was just pressed; its repeats, if any, and its release follow.
    First,
    /// The platform repeated a key that is still held; its release follows.
    AutoRepeat,
    /// A key-down no repeat or release follows. A host that has a character but no key for it
    /// (Windows' Alt+numpad entry, which posts the character alone) reports one: nothing holds
    /// that key, so nothing waits for its release.
    Unpaired,
}

/// Which of several keys with the same meaning was used: the W3C `location` value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[expect(
    clippy::exhaustive_enums,
    reason = "the W3C `KeyboardEvent.location` values, which no platform extends"
)]
pub enum Location {
    /// The only key with this meaning, or a location the platform does not report.
    #[default]
    Standard,
    /// The left-hand key of a pair, such as the left Shift.
    Left,
    /// The right-hand key of a pair, such as the right Shift.
    Right,
    /// A key on the numeric keypad.
    Numpad,
}

/// Whether an input method was composing text when a key changed.
///
/// A shortcut must not fire on a key that arrives during a composition: the input method owns
/// it (Enter commits the composition, it does not submit a form).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[expect(
    clippy::exhaustive_enums,
    reason = "an input method was composing or it was not"
)]
pub enum ImeComposition {
    /// No composition was in progress.
    #[default]
    Inactive,
    /// An input method was composing.
    Active,
}

/// One key press, repeat or release.
///
/// Built with [`KeyEvent::new`] and the `with_*` methods.
///
/// A key a host can't place physically has [`Code::Unidentified`] and is known by its
/// [`key`](Self::key) alone, so a host gives such a key's repeats and release the `key` it
/// reported at the key-down, even when a modifier changed the key's meaning while it was held.
/// A host that has no release to report marks the key-down [`KeyPress::Unpaired`].
///
/// # Examples
///
/// ```
/// use flui_platform::EventTime;
/// use flui_platform::input::keyboard::{
///     Code, ImeComposition, Key, KeyEvent, KeyPress, KeyState, Location, Modifiers, NamedKey,
/// };
///
/// let enter = KeyEvent::new(
///     KeyState::Down(KeyPress::AutoRepeat),
///     Key::Named(NamedKey::Enter),
///     Code::NumpadEnter,
///     EventTime::from_nanos(7),
/// )
/// .with_location(Location::Numpad)
/// .with_modifiers(Modifiers::CONTROL);
/// assert!(matches!(enter.state, KeyState::Down(_)));
/// assert_eq!(enter.composition, ImeComposition::Inactive);
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct KeyEvent {
    /// Pressed, repeated or released.
    pub state: KeyState,
    /// What the key means under the active layout.
    pub key: Key,
    /// The physical key.
    pub code: Code,
    /// Which of several same-meaning keys was used.
    pub location: Location,
    /// Modifier/toggle states reported active when the key changed, including
    /// a modifier key's own change. Source facts are not command interpretation.
    pub modifiers: Modifiers,
    /// Whether an input method was composing when the key changed.
    pub composition: ImeComposition,
    /// When the platform observed the change.
    pub time: EventTime,
    press: Option<PressId>,
}

impl KeyEvent {
    /// A `state` change of `key` with no modifiers, at the standard location, outside any
    /// composition.
    #[must_use]
    pub const fn new(state: KeyState, key: Key, code: Code, time: EventTime) -> Self {
        Self {
            state,
            key,
            code,
            location: Location::Standard,
            modifiers: Modifiers::NONE,
            composition: ImeComposition::Inactive,
            time,
            press: None,
        }
    }

    /// The press this change belongs to, as the host that decoded it minted it: the same id on the
    /// key-down, on its repeats and on the release that ends it. `None` for an event no host decoded
    /// (a synthesized or replayed one), for a release the host makes up as the keyboard leaves the
    /// window and what comes of the key after it, and on a host that opens nothing by a press.
    #[must_use]
    pub const fn press(&self) -> Option<PressId> {
        self.press
    }

    /// This event of the press `press`, which the host minted as the key went down.
    #[must_use]
    pub fn with_press(self, press: PressId) -> Self {
        Self {
            press: Some(press),
            ..self
        }
    }

    /// This event at `location`.
    #[must_use]
    pub fn with_location(self, location: Location) -> Self {
        Self { location, ..self }
    }

    /// This event with `modifiers` held.
    #[must_use]
    pub fn with_modifiers(self, modifiers: Modifiers) -> Self {
        Self { modifiers, ..self }
    }

    /// This event arriving during or outside an input method's `composition`.
    #[must_use]
    pub fn with_composition(self, composition: ImeComposition) -> Self {
        Self {
            composition,
            ..self
        }
    }
}

#[cfg(test)]
mod tests {
    use std::hash::{DefaultHasher, Hash, Hasher};

    use super::*;

    fn hash_of(key: &Key) -> u64 {
        let mut hasher = DefaultHasher::new();
        key.hash(&mut hasher);
        hasher.finish()
    }

    #[test]
    fn inline_and_heap_key_text_preserve_debug_equality_and_hash() {
        let short = Key::character("😀");
        assert_eq!(format!("{short:?}"), r#"Character(KeyText("😀"))"#);
        let boundary = "a".repeat(INLINE_KEY_TEXT_BYTES);
        let over_boundary = "a".repeat(INLINE_KEY_TEXT_BYTES + 1);
        let boundary_key = Key::character(&boundary);
        let over_key = Key::character(over_boundary.clone());
        assert_eq!(boundary_key, Key::character(boundary.clone()));
        assert_eq!(hash_of(&boundary_key), hash_of(&Key::character(&boundary)));
        assert_eq!(over_key, Key::character(&over_boundary));
        assert_eq!(hash_of(&over_key), hash_of(&Key::character(&over_boundary)));
    }
}
