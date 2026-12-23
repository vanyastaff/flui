//! Redaction (ADR-0215 §5, ADR-0241 §4): unless the session keeps text, a trace replaces typed
//! text and every text-bearing field the app reports with
//! [`REDACTED`].
//!
//! The rule is by field name, over the JSON a row carries: every string under one of
//! [`TEXT_FIELDS`], however deep, is replaced, and so is a key under one of [`KEY_FIELDS`] that
//! may have typed a character. A command's [`TextMatch`] (an object with a `match` field) is the
//! caller's own selector or expectation, as written in the test, and is kept, so a replay
//! re-resolves it. The protocol's schema test holds every string field of the wire to one side: a
//! new one that carries text fails it until it joins a list.
//!
//! [`TextMatch`]: flui_protocol::locator::TextMatch

use flui_protocol::input::gestures::chord_keys;
use flui_protocol::input_recording::REDACTED;
use serde_json::Value;

/// The fields whose strings a trace redacts: the names, values, descriptions and titles the app
/// shows, the text typed into it (a key's character, an input method's commit, as ADR-0215 §5
/// redacts them), its announcements, the outline lines that quote them, the token a session is
/// admitted with, the source file a build or reload report names (absolute for a file outside the
/// workspace, so it can name the author's home directory), the item or body of the author's code
/// a reload report names, the element path a log entry names (it holds the keys the author
/// gave, which can quote the app's data), and the lines a process wrote to its standard error,
/// which can quote anything the app held.
pub const TEXT_FIELDS: &[&str] = &[
    "body",
    "candidates",
    "character",
    "commit",
    "covered_by",
    "description",
    "file",
    "item",
    "label",
    "message",
    "name",
    "outline",
    "path",
    "stderr",
    "text",
    "title",
    "token",
    "value",
];

/// The fields whose strings name keys, alone (a key action's `key`) or in a list (the chords
/// `element.press_keys` presses, the keys a window holds or let go). A key that types a character
/// is named by that character, so a password typed key by key is spelled out in them: a string is
/// kept only when every key it names is one of [`NAMED_KEYS`], or when it is a shortcut, a chord
/// held with Control or Meta and with no key that turns it back into a character (Alt, which
/// Windows and macOS type with, or AltGr). A single key held by an earlier action is not known to
/// be part of a shortcut, and is redacted.
pub const KEY_FIELDS: &[&str] = &["key", "keys"];

/// The keys a trace names whatever it redacts: those that type no text, by their W3C names. A name
/// that is not here (one the app would refuse, `Hunter2`) may be text put where a key goes.
pub const NAMED_KEYS: &[&str] = &[
    "Alt",
    "AltGraph",
    "ArrowDown",
    "ArrowLeft",
    "ArrowRight",
    "ArrowUp",
    "Backspace",
    "CapsLock",
    "ContextMenu",
    "Control",
    "Copy",
    "Cut",
    "Dead",
    "Delete",
    "End",
    "Enter",
    "Escape",
    "F1",
    "F10",
    "F11",
    "F12",
    "F13",
    "F14",
    "F15",
    "F16",
    "F17",
    "F18",
    "F19",
    "F2",
    "F20",
    "F21",
    "F22",
    "F23",
    "F24",
    "F3",
    "F4",
    "F5",
    "F6",
    "F7",
    "F8",
    "F9",
    "Fn",
    "Help",
    "Home",
    "Insert",
    "Meta",
    "NumLock",
    "PageDown",
    "PageUp",
    "Paste",
    "Pause",
    "PrintScreen",
    "Redo",
    "ScrollLock",
    "Shift",
    "Tab",
    "Undo",
];

/// Redact what an app answered or sent: see the [module docs](self).
pub(crate) fn output(value: &mut Value) {
    walk(value, Field::Plain, false);
}

/// Redact a command's parameters, keeping its text matches: see the [module docs](self).
pub(crate) fn params(value: &mut Value) {
    walk(value, Field::Plain, true);
}

/// Whether `value` holds the redaction mark anywhere: text a trace replaced.
pub(crate) fn holds_redaction(value: &Value) -> bool {
    match value {
        Value::String(text) => text == REDACTED,
        Value::Array(items) => items.iter().any(holds_redaction),
        Value::Object(fields) => fields.values().any(holds_redaction),
        _ => false,
    }
}

/// What the field a value stands under says of its strings.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Field {
    /// Nothing: they are kept.
    Plain,
    /// They name keys.
    Keys,
    /// They are text, however deep.
    Text,
}

fn walk(value: &mut Value, field: Field, keep_matches: bool) {
    match value {
        Value::Object(fields) => {
            if keep_matches && fields.contains_key("match") {
                return;
            }
            for (name, child) in fields.iter_mut() {
                let field = if field == Field::Text || TEXT_FIELDS.contains(&name.as_str()) {
                    Field::Text
                } else if KEY_FIELDS.contains(&name.as_str()) {
                    Field::Keys
                } else {
                    Field::Plain
                };
                walk(child, field, keep_matches);
            }
        }
        Value::Array(items) => {
            for item in items {
                walk(item, field, keep_matches);
            }
        }
        Value::String(text) if field == Field::Text || (field == Field::Keys && may_type(text)) => {
            REDACTED.clone_into(text);
        }
        _ => {}
    }
}

/// Whether `chord`, one key or several joined by `+`, may have typed a character: see
/// [`KEY_FIELDS`].
fn may_type(chord: &str) -> bool {
    // What does not read as a chord is text put where one goes.
    let Ok(keys) = chord_keys(chord) else {
        return true;
    };
    let held = |name: &str| keys.contains(&name);
    let shortcut = (held("Control") || held("Meta")) && !held("Alt") && !held("AltGraph");
    keys.iter().any(|key| {
        // A key of a shortcut is one character; a longer name that is no key is text.
        let character = shortcut && key.chars().count() == 1;
        !character && !NAMED_KEYS.contains(key)
    })
}
