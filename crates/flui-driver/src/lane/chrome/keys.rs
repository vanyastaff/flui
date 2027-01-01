//! The keys of a US keyboard, by the name and by the character each carries, as the DevTools
//! protocol's `Input.dispatchKeyEvent` names them, and the clusters a text is typed in.
//!
//! A page reads four things of a key: its name (`key`), its place on the keyboard (`code`), its
//! legacy number (`keyCode`, a Windows virtual key) and which of two like keys it is (`location`).
//! A character no key here carries has its name and its text alone.

use icu_segmenter::GraphemeClusterSegmenter;

/// Which of two like keys a key is, as `KeyboardEvent.location` numbers them: the left one.
const LEFT: u8 = 1;

/// One key as a page is told of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Key {
    /// `KeyboardEvent.key`.
    pub name: String,
    /// `KeyboardEvent.code`; empty for a character no key of the keyboard carries.
    pub code: &'static str,
    /// The Windows virtual key; 0 for such a character.
    pub virtual_key: u16,
    /// `KeyboardEvent.location`.
    pub location: u8,
    /// What it types, with nothing held that makes it a shortcut.
    pub text: Option<String>,
    /// Whether the keyboard gives it with Shift down.
    pub is_shifted: bool,
}

/// The keys that are named and type no character of their name: name, code, virtual key, text.
const NAMED: &[(&str, &str, u16, Option<&str>)] = &[
    ("Cancel", "Abort", 0x03, None),
    ("Backspace", "Backspace", 0x08, None),
    ("Tab", "Tab", 0x09, None),
    ("Clear", "NumpadClear", 0x0C, None),
    ("Enter", "Enter", 0x0D, Some("\r")),
    ("Shift", "ShiftLeft", 0x10, None),
    ("Control", "ControlLeft", 0x11, None),
    ("Alt", "AltLeft", 0x12, None),
    ("Pause", "Pause", 0x13, None),
    ("CapsLock", "CapsLock", 0x14, None),
    ("Escape", "Escape", 0x1B, None),
    ("PageUp", "PageUp", 0x21, None),
    ("PageDown", "PageDown", 0x22, None),
    ("End", "End", 0x23, None),
    ("Home", "Home", 0x24, None),
    ("ArrowLeft", "ArrowLeft", 0x25, None),
    ("ArrowUp", "ArrowUp", 0x26, None),
    ("ArrowRight", "ArrowRight", 0x27, None),
    ("ArrowDown", "ArrowDown", 0x28, None),
    ("Insert", "Insert", 0x2D, None),
    ("Delete", "Delete", 0x2E, None),
    ("Help", "Help", 0x2F, None),
    ("Meta", "MetaLeft", 0x5B, None),
    ("ContextMenu", "ContextMenu", 0x5D, None),
    ("F1", "F1", 0x70, None),
    ("F2", "F2", 0x71, None),
    ("F3", "F3", 0x72, None),
    ("F4", "F4", 0x73, None),
    ("F5", "F5", 0x74, None),
    ("F6", "F6", 0x75, None),
    ("F7", "F7", 0x76, None),
    ("F8", "F8", 0x77, None),
    ("F9", "F9", 0x78, None),
    ("F10", "F10", 0x79, None),
    ("F11", "F11", 0x7A, None),
    ("F12", "F12", 0x7B, None),
];

/// The keys that carry a character: the character, the one Shift gives, code, virtual key.
const CHARACTERS: &[(char, char, &str, u16)] = &[
    (' ', ' ', "Space", 0x20),
    ('0', ')', "Digit0", 0x30),
    ('1', '!', "Digit1", 0x31),
    ('2', '@', "Digit2", 0x32),
    ('3', '#', "Digit3", 0x33),
    ('4', '$', "Digit4", 0x34),
    ('5', '%', "Digit5", 0x35),
    ('6', '^', "Digit6", 0x36),
    ('7', '&', "Digit7", 0x37),
    ('8', '*', "Digit8", 0x38),
    ('9', '(', "Digit9", 0x39),
    ('a', 'A', "KeyA", 0x41),
    ('b', 'B', "KeyB", 0x42),
    ('c', 'C', "KeyC", 0x43),
    ('d', 'D', "KeyD", 0x44),
    ('e', 'E', "KeyE", 0x45),
    ('f', 'F', "KeyF", 0x46),
    ('g', 'G', "KeyG", 0x47),
    ('h', 'H', "KeyH", 0x48),
    ('i', 'I', "KeyI", 0x49),
    ('j', 'J', "KeyJ", 0x4A),
    ('k', 'K', "KeyK", 0x4B),
    ('l', 'L', "KeyL", 0x4C),
    ('m', 'M', "KeyM", 0x4D),
    ('n', 'N', "KeyN", 0x4E),
    ('o', 'O', "KeyO", 0x4F),
    ('p', 'P', "KeyP", 0x50),
    ('q', 'Q', "KeyQ", 0x51),
    ('r', 'R', "KeyR", 0x52),
    ('s', 'S', "KeyS", 0x53),
    ('t', 'T', "KeyT", 0x54),
    ('u', 'U', "KeyU", 0x55),
    ('v', 'V', "KeyV", 0x56),
    ('w', 'W', "KeyW", 0x57),
    ('x', 'X', "KeyX", 0x58),
    ('y', 'Y', "KeyY", 0x59),
    ('z', 'Z', "KeyZ", 0x5A),
    (';', ':', "Semicolon", 0xBA),
    ('=', '+', "Equal", 0xBB),
    (',', '<', "Comma", 0xBC),
    ('-', '_', "Minus", 0xBD),
    ('.', '>', "Period", 0xBE),
    ('/', '?', "Slash", 0xBF),
    ('`', '~', "Backquote", 0xC0),
    ('[', '{', "BracketLeft", 0xDB),
    ('\\', '|', "Backslash", 0xDC),
    (']', '}', "BracketRight", 0xDD),
    ('\'', '"', "Quote", 0xDE),
];

impl Key {
    /// The key `name` names: one of the W3C's names, or the character it types. `None` for a name
    /// the keyboard has no key for, a control character, and more than one character.
    #[must_use]
    pub fn named(name: &str) -> Option<Self> {
        if let Some(&(name, code, virtual_key, text)) =
            NAMED.iter().find(|(named, ..)| *named == name)
        {
            return Some(Self {
                name: name.to_owned(),
                code,
                virtual_key,
                location: if matches!(name, "Shift" | "Control" | "Alt" | "Meta") {
                    LEFT
                } else {
                    0
                },
                text: text.map(str::to_owned),
                is_shifted: false,
            });
        }
        let mut characters = name.chars();
        let character = characters.next()?;
        (characters.next().is_none() && !character.is_control()).then(|| Self::typing(character))
    }

    /// The key that types `character`.
    fn typing(character: char) -> Self {
        let place = CHARACTERS
            .iter()
            .find(|(plain, shifted, ..)| [*plain, *shifted].contains(&character));
        let (code, virtual_key, is_shifted) = place
            .map_or(("", 0, false), |&(plain, _, code, virtual_key)| {
                (code, virtual_key, plain != character)
            });
        Self {
            name: character.to_string(),
            code,
            virtual_key,
            location: 0,
            text: Some(character.to_string()),
            is_shifted,
        }
    }

    /// The key with Shift held down: the character Shift gives it.
    #[must_use]
    pub fn with_shift(self) -> Self {
        let shifted = CHARACTERS
            .iter()
            .find(|(plain, ..)| self.name.chars().eq([*plain]))
            .map(|&(_, shifted, ..)| shifted);
        match shifted {
            Some(shifted) => Self::typing(shifted),
            None => self,
        }
    }

    /// Whether this is the key `other` is, in either case of its letter.
    #[must_use]
    pub fn is_same(&self, other: &Self) -> bool {
        if self.code.is_empty() {
            self.name == other.name
        } else {
            self.code == other.code
        }
    }
}

/// What types one grapheme cluster of a text.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ClusterInput {
    /// A key, pressed and released.
    Key(Key),
    /// A cluster no one key types, inserted as an input method commits it.
    Inserted(String),
}

/// What types `text`, a cluster at a time: a line break is Enter, a tab is Tab.
///
/// # Errors
///
/// The first control character other than those, which nothing types.
pub fn typed(text: &str) -> Result<Vec<ClusterInput>, char> {
    let segmenter = const { GraphemeClusterSegmenter::new() };
    let boundaries: Vec<usize> = segmenter.segment_str(text).collect();
    boundaries
        .windows(2)
        .map(|pair| {
            let cluster = &text[pair[0]..pair[1]];
            let name = match cluster {
                "\r\n" | "\n" | "\r" => "Enter",
                "\t" => "Tab",
                other => other,
            };
            if let Some(control) = name.chars().find(|c| c.is_control()) {
                return Err(control);
            }
            Ok(Key::named(name).map_or_else(
                || ClusterInput::Inserted(cluster.to_owned()),
                ClusterInput::Key,
            ))
        })
        .collect()
}
