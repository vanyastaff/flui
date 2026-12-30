//! Redaction (ADR-0215 §5, ADR-0241 §4): unless the session keeps text, a trace replaces typed
//! text and every text-bearing field the app reports with
//! [`REDACTED`].
//!
//! The rule goes along the protocol's own schema of the row, over the JSON it carries. A string the
//! protocol closes (a word of a vocabulary, a handle) is kept. One it leaves open is replaced under
//! [`TEXT_FIELDS`], however deep, and under [`KEY_FIELDS`] when the key may have typed a character;
//! the protocol's schema test holds every open field to one side, so a new one that carries text
//! fails it until it joins a list. The numbers in an inspected node's fields are replaced too: a
//! caret's offset says how long the text beside it is, and a view's number is what the app shows.
//! So is all that an operation takes or is given, under [`ARGUMENT_FIELDS`].
//! What the protocol does not describe (a field another version's app sent, a caller's mistake) is
//! replaced with the name it stood under, since nothing says what it is. A command's [`TextMatch`]
//! (where the schema has one) and the label of the command it asks for are the caller's own, as
//! written in the test, and are kept, so a replay re-resolves them.
//!
//! [`TextMatch`]: flui_protocol::locator::TextMatch

use flui_protocol::dialog::DialogAnswer;
use flui_protocol::input::gestures::chord_keys;
use flui_protocol::input_recording::REDACTED;
use flui_protocol::method::{self, Method as _};
use serde::Deserialize as _;
use serde_json::{Map, Value, json};

use crate::error::Error;

use super::handles::{Place, WireSchema, WireString, kind_of};

/// The fields whose strings a trace redacts: the names, values, descriptions and titles the app
/// shows, the text typed into it (a key's character, an input method's commit, as ADR-0215 §5
/// redacts them), its announcements, the outline lines that quote them, the token a session is
/// admitted with, the source file a build or reload report names (absolute for a file outside the
/// workspace, so it can name the author's home directory), the item or body of the author's code
/// a reload report names, the element path a log entry names (it holds the keys the author
/// gave, which can quote the app's data), what an audit found and why it could not judge (they quote
/// the text on screen), and the lines a process wrote to its standard error,
/// which can quote anything the app held, how a render object is configured, and what a dialog says and is answered with: its labels, its
/// folder, the names and paths of files.
pub const TEXT_FIELDS: &[&str] = &[
    "accept_label",
    "body",
    "candidates",
    "character",
    "commands",
    "commit",
    "covered_by",
    "description",
    "detail",
    "directory",
    "file",
    "file_names",
    "item",
    "label",
    "message",
    "name",
    "outline",
    "path",
    "paths",
    "reason",
    "set",
    "stderr",
    "suggested_name",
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

/// The fields that hold what an operation takes or is given: the arguments of a call, the forms of an
/// element's commands, and the ones a refusal echoes. Every text, number and flag there is replaced,
/// since nothing on this side tells a count from a code someone typed. The names a call gives its
/// arguments by are kept, as the label of the command is.
pub const ARGUMENT_FIELDS: &[&str] = &["arguments", "forms"];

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

/// Redact what `method` answered: see the [module docs](self).
pub(crate) fn output(schema: &WireSchema, method: &str, value: &mut Value) {
    let walk = Walk { selectors: false };
    walk.over(value, schema.method(method, true).as_ref(), Field::Plain);
}

/// Redact an event line, its name and its parameters: see the [module docs](self).
pub(crate) fn event(schema: &WireSchema, value: &mut Value) {
    let walk = Walk { selectors: false };
    walk.over(value, Some(&schema.event()), Field::Plain);
}

/// Redact the parameters of a call to `method`, keeping its text matches: see the
/// [module docs](self). Parameters the method does not read are refused before anything of them
/// means anything, so what each of their values is is not known, and all are redacted.
pub(crate) fn params(schema: &WireSchema, method: &str, value: &mut Value) {
    let place = schema.method(method, false);
    if let Some(place) = &place
        && crate::connection::parsed_call_repeats(method, value).is_none()
    {
        all_but_field_names(value, place);
        return;
    }
    let walk = Walk { selectors: true };
    walk.over(value, place.as_ref(), Field::Plain);
}

/// Put the length and the SHA-256 of each file `params` of a call to `method` hold in the place of its
/// bytes, whether or not the trace keeps text: a file someone gave an application is theirs, and a
/// trace is read by others (ADR-0558 §4). The answer is written in the protocol's own form. What does
/// not read as one may hold a file anywhere, and none of it is kept.
pub(crate) fn leave_out_files(method: &str, params: &mut Value) {
    if method != method::DialogAnswer::NAME {
        return;
    }
    let Some(fields) = params.as_object_mut() else {
        *params = mark();
        return;
    };
    for (name, value) in fields {
        let is_handle = || value.as_str().is_some_and(|text| kind_of(text).is_some());
        match name.as_str() {
            "window" | "dialog" if is_handle() => {}
            "answer" => *value = without_files(value),
            _ => *value = mark(),
        }
    }
}

/// `answer` with the digest of each file in the place of its bytes.
fn without_files(answer: &Value) -> Value {
    let Ok(mut read) = DialogAnswer::deserialize(answer) else {
        return mark();
    };
    let (given, at) = match &mut read {
        DialogAnswer::Files(files) => (files.as_mut_slice(), "/files"),
        DialogAnswer::Folder(folder) => (folder.files.as_mut_slice(), "/folder/files"),
        _ => (&mut [][..], ""),
    };
    let digests: Vec<Value> = (given.iter_mut())
        .map(|file| {
            let contents = std::mem::take(&mut file.contents);
            json!({
                "bytes": contents.len(),
                "sha256": super::writer::sha256_hex(contents.as_slice()),
            })
        })
        .collect();
    let Ok(mut written) = serde_json::to_value(&read) else {
        return mark();
    };
    let places = written.pointer_mut(at).and_then(Value::as_array_mut);
    for (place, digest) in places.into_iter().flatten().zip(digests) {
        place["contents"] = digest;
    }
    written
}

/// Whether `error`, answered to a call to `method`, may quote a file the call held: an application says
/// what it could not read of an answer in the answer's own words.
pub(crate) fn may_quote_a_file(method: &str, error: &Error) -> bool {
    method == method::DialogAnswer::NAME && matches!(error, Error::InvalidArgument { .. })
}

/// Whether [`leave_out_files`] took a file from `params`, which nothing can send again.
pub(crate) fn lacks_a_file(method: &str, params: &Value) -> bool {
    let files = |at: &str| params.pointer(at).and_then(Value::as_array);
    method == method::DialogAnswer::NAME
        && (holds_redaction(params)
            || (files("/answer/files").into_iter())
                .chain(files("/answer/folder/files"))
                .any(|files| !files.is_empty()))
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

/// The mark in the place of a value.
fn mark() -> Value {
    Value::String(REDACTED.to_owned())
}

/// Replace all of `value` but the names of the fields the protocol has at `place`.
fn all_but_field_names(value: &mut Value, place: &Place<'_>) {
    match value {
        Value::Object(fields) => {
            each_known_field(fields, Some(place), |_, child, place| {
                if let Some(place) = place {
                    all_but_field_names(child, place);
                }
            });
        }
        Value::Array(items) => {
            let place = place.item();
            for item in items {
                all_but_field_names(item, &place);
            }
        }
        Value::Null => {}
        Value::Bool(_) | Value::Number(_) | Value::String(_) => *value = mark(),
    }
}

/// Run `redact` over each of `fields` with its place, and put one field named and valued by the
/// mark in the place of those the protocol does not have at `place`: nothing says what one is, and
/// its name can be the text itself.
fn each_known_field(
    fields: &mut Map<String, Value>,
    place: Option<&Place<'_>>,
    mut redact: impl FnMut(&str, &mut Value, Option<&Place<'_>>),
) {
    let before = fields.len();
    fields.retain(|name, child| {
        let place = place.map(|place| place.field(name));
        let known = place.as_ref().is_none_or(Place::is_known);
        if known {
            redact(name, child, place.as_ref());
        }
        known
    });
    if fields.len() < before {
        fields.insert(REDACTED.to_owned(), mark());
    }
}

/// What a field of an inspected node holds, `{"type": "duration", "value": {"nanos": 8}}`: no
/// other object of the protocol has both names.
fn inspected_value(fields: &mut Map<String, Value>) -> Option<&mut Value> {
    fields
        .contains_key("type")
        .then(|| fields.get_mut("value"))?
}

/// Replace every number in `value`.
fn redact_numbers(value: &mut Value) {
    match value {
        Value::Object(fields) => fields.values_mut().for_each(redact_numbers),
        Value::Array(items) => items.iter_mut().for_each(redact_numbers),
        Value::Number(_) => *value = mark(),
        Value::Null | Value::Bool(_) | Value::String(_) => {}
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
    /// They are what an operation takes or is given: text, numbers and flags.
    Arguments,
    /// They are the caller's selector.
    Selector,
}

/// A redaction of one value.
#[derive(Clone, Copy)]
struct Walk {
    /// Whether a text match is the caller's own, which is kept.
    selectors: bool,
}

impl Walk {
    /// Redact `value`, which stands at `place` of the wire under `field`; at no place when it is
    /// not of a row (a pixel command, whose fields are the driver's own and hold no text).
    fn over(self, value: &mut Value, place: Option<&Place<'_>>, field: Field) {
        if let Some(place) = place
            && !place.is_known()
        {
            // Nothing says what the protocol does not describe, a number in it included.
            all_but_field_names(value, place);
            return;
        }
        // The caller's own text match, in full or as the bare string that is the whole text.
        let field = if self.selectors && place.is_some_and(Place::is_text_match) {
            Field::Selector
        } else {
            field
        };
        match value {
            Value::Object(fields) => {
                // A composition's `cursor` counts the characters of its text. An argument may be called so,
                // and its name is kept.
                if field != Field::Arguments {
                    fields.remove("cursor");
                }
                if let Some(inspected) = inspected_value(fields) {
                    // A caret's offset or a length says how long the text beside it is, and a
                    // view's number is what the app shows.
                    redact_numbers(inspected);
                }
                each_known_field(fields, place, |name, child, place| {
                    let field = if field == Field::Arguments || ARGUMENT_FIELDS.contains(&name) {
                        Field::Arguments
                    } else if field == Field::Selector {
                        Field::Selector
                    } else if field == Field::Text || TEXT_FIELDS.contains(&name) {
                        Field::Text
                    } else if KEY_FIELDS.contains(&name) {
                        Field::Keys
                    } else {
                        Field::Plain
                    };
                    self.over(child, place, field);
                });
            }
            Value::Array(items) => {
                let place = place.map(Place::item);
                for item in items {
                    self.over(item, place.as_ref(), field);
                }
            }
            Value::String(text) => {
                let private = match place.map(Place::string) {
                    // A word of the protocol's is not the app's, whatever field it is in.
                    Some(Some(WireString::Closed)) => false,
                    // The protocol has no string here, so nothing says what it is.
                    Some(None) => true,
                    Some(Some(WireString::Free)) | None => match field {
                        Field::Plain | Field::Selector => false,
                        Field::Keys => may_type(text),
                        Field::Text | Field::Arguments => true,
                    },
                };
                if private {
                    REDACTED.clone_into(text);
                }
            }
            Value::Bool(_) | Value::Number(_) if field == Field::Arguments => *value = mark(),
            Value::Null | Value::Bool(_) | Value::Number(_) => {}
        }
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
