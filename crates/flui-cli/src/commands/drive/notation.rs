//! How a flag spells what the protocol writes as an object: a locator, a target, a text
//! criterion, a point, a rectangle. Each also reads as the protocol's JSON, for what the short
//! form does not say.
//!
//! A locator is its criteria joined by commas:
//!
//! ```text
//! role=button,name=Save            the button whose name is exactly Save
//! name*=Save                       a name that contains Save (^= starts with)
//! role=check_box,checked=false,nth=1
//! name="Save, then close"          a text with a comma is quoted
//! ```

use flui_protocol::dialog::{DialogId, FileGiven, MAX_ANSWER_BYTES};
use flui_protocol::framing::MAX_LINE;
use flui_protocol::geometry::{LogicalPoint, LogicalRect};
use flui_protocol::inspect::InspectHandle;
use flui_protocol::locator::{Locator, Pick, StateFilter, TextMatch};
use flui_protocol::references::ChangeId;
use flui_protocol::session::{QualifiedHandle, ReadQualifiedError};
use flui_protocol::trail::TrailEntryId;
use flui_protocol::tree::{ElementId, ElementRef, WindowId};
use flui_protocol::wire::{CheckedState, Role};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::io::Read as _;
use std::str::FromStr;

/// The criteria a locator's short form has, for its errors.
const CRITERIA: &str = "role, name, value, description, identifier, window, checked, disabled, \
                        focused, expanded, selected, root, first, last or nth";

/// `text` as JSON, when it opens as an object does.
fn object(text: &str) -> Option<Result<Value, String>> {
    text.trim_start()
        .starts_with('{')
        .then(|| serde_json::from_str(text).map_err(|error| error.to_string()))
}

/// `text` as the JSON of a `T`, which holds no handle, when it opens as an object does.
fn object_of<T: DeserializeOwned>(text: &str) -> Option<Result<Value, String>> {
    object(text).map(|read| {
        let value = read?;
        T::deserialize(&value).map_err(|error| error.to_string())?;
        Ok(value)
    })
}

fn written(value: &impl serde::Serialize) -> Value {
    serde_json::to_value(value).expect("BUG: a protocol type serializes")
}

/// A text criterion: the whole text, or the protocol's JSON.
pub(super) fn text_match(text: &str) -> Result<Value, String> {
    object_of::<TextMatch>(text).unwrap_or_else(|| Ok(written(&TextMatch::exact(text))))
}

/// A locator in its short form or as JSON.
pub(super) fn locator(text: &str) -> Result<Value, String> {
    object(text).unwrap_or_else(|| criteria(text))
}

/// What an action is aimed at: an element (`w3/e12`, or `e12` in the app's only window), a
/// locator in its short form, or JSON.
pub(super) fn target(text: &str) -> Result<Value, String> {
    if let Some(read) = object(text) {
        return read;
    }
    if let Ok(element) = element(text) {
        return Ok(json!({ "element": element }));
    }
    locator(text).map(|locator| json!({ "locator": locator }))
}

/// An element's handle: `w3/e12`, or `e12`, whose window the call fills in once it knows the
/// app has one.
pub(super) fn element(text: &str) -> Result<Value, String> {
    handle::<ElementRef>(text)
        .or_else(|| handle::<ElementId>(text))
        .ok_or_else(|| {
            format!(
                "`{text}` is not an element; `flui drive window snapshot` names them \
                 (`w3/e12@7f2m`, or `e12@7f2m` when the app has one window)"
            )
        })
}

/// An element's handle in a window named beside it: `e12`.
pub(super) fn element_id(text: &str) -> Result<Value, String> {
    handle::<ElementId>(text).ok_or_else(|| {
        format!(
            "`{text}` is not an element of the window; `flui drive window snapshot` names them \
             (`e12@7f2m`)"
        )
    })
}

/// A window's handle.
pub(super) fn window(text: &str) -> Result<Value, String> {
    handle::<WindowId>(text).ok_or_else(|| {
        format!("`{text}` is not a window; `flui drive window list` names them (`w3@7f2m`)")
    })
}

/// An entry of the application's trail.
pub(super) fn trail_entry(text: &str) -> Result<Value, String> {
    handle::<TrailEntryId>(text).ok_or_else(|| {
        format!(
            "`{text}` is not an entry of the trail; `flui drive app trail` names them (`t47@7f2m`)"
        )
    })
}

/// A dialog of a window.
pub(super) fn dialog(text: &str) -> Result<Value, String> {
    handle::<DialogId>(text).ok_or_else(|| {
        format!("`{text}` is not a dialog; `flui drive window dialog` names it (`d3@7f2m`)")
    })
}

/// A change of a reference.
pub(super) fn change(text: &str) -> Result<Value, String> {
    let id = text.parse::<ChangeId>().map_err(|_| {
        format!(
            "`{text}` is not a change; `flui drive references list` names them (`0f3a9c2b6d417e58`)"
        )
    })?;
    Ok(Value::from(id.to_string()))
}

/// A node of an inspected tree.
pub(super) fn inspect_node(text: &str) -> Result<Value, String> {
    handle::<InspectHandle>(text).ok_or_else(|| {
        format!(
            "`{text}` is not a node of an inspected tree; `flui drive inspect` names them (`v3.2@7f2m`)"
        )
    })
}

/// `text` when it is the handle of an `H`, whatever run of the app it says it is of: the call reads
/// that, and refuses a handle that does not say, or says it of each part.
fn handle<H: FromStr>(text: &str) -> Option<Value> {
    let is_handle = QualifiedHandle::unmarked(text).parse::<H>().is_ok()
        || QualifiedHandle::read(text) == Err(ReadQualifiedError::MarkedTwice);
    is_handle.then(|| Value::from(text))
}

/// `X,Y` in a window's logical coordinates.
pub(super) fn point(text: &str) -> Result<Value, String> {
    if let Some(read) = object_of::<LogicalPoint>(text) {
        return read;
    }
    let [x, y] = numbers(text).ok_or_else(|| format!("`{text}` is not a point `X,Y`"))?;
    Ok(json!({ "x": x, "y": y }))
}

/// `X,Y,WIDTH,HEIGHT` in a window's logical coordinates.
pub(super) fn rect(text: &str) -> Result<Value, String> {
    if let Some(read) = object_of::<LogicalRect>(text) {
        return read;
    }
    let [x, y, width, height] =
        numbers(text).ok_or_else(|| format!("`{text}` is not a rectangle `X,Y,WIDTH,HEIGHT`"))?;
    Ok(json!({ "x": x, "y": y, "width": width, "height": height }))
}

/// Exactly `N` finite numbers joined by commas.
fn numbers<const N: usize>(text: &str) -> Option<[f64; N]> {
    let numbers: Vec<f64> = text
        .split(',')
        .map(|part| part.trim().parse::<f64>().ok().filter(|n| n.is_finite()))
        .collect::<Option<_>>()?;
    numbers.try_into().ok()
}

/// JSON written in place, read from a file (`@path`) or from standard input (`@-`).
pub(super) fn json_text(text: &str) -> Result<Value, String> {
    let read = match text.strip_prefix('@') {
        None => text.to_owned(),
        Some("-") => bounded(std::io::stdin().lock())
            .map_err(|error| format!("could not read standard input: {error}"))?,
        Some(path) => std::fs::File::open(path)
            .and_then(bounded)
            .map_err(|error| format!("could not read {path}: {error}"))?,
    };
    serde_json::from_str::<Value>(&read).map_err(|error| error.to_string())
}

/// The file at the path `text`, by its own name and with what it holds, or JSON as [`json_text`]
/// reads it where `text` opens an object.
pub(super) fn file(text: &str) -> Result<Value, String> {
    if text.starts_with('{') {
        return json_text(text);
    }
    let path = std::path::Path::new(text);
    let name = (path.file_name().and_then(|name| name.to_str()))
        .ok_or_else(|| format!("`{text}` does not end in the name of a file"))?;
    let mut contents = Vec::new();
    let limit = u64::try_from(MAX_ANSWER_BYTES).unwrap_or(u64::MAX);
    std::fs::File::open(path)
        .and_then(|file| file.take(limit + 1).read_to_end(&mut contents))
        .map_err(|error| format!("could not read {text}: {error}"))?;
    if contents.len() > MAX_ANSWER_BYTES {
        return Err(format!(
            "{text} is longer than the {MAX_ANSWER_BYTES} bytes an answer may hold: \
             `flui drive dialog answer-path` has the application open it by its path"
        ));
    }
    serde_json::to_value(FileGiven::new(name.to_owned(), contents))
        .map_err(|error| error.to_string())
}

/// The text of `source`, at most what one line of the protocol carries: a call with more could
/// not be sent.
fn bounded(source: impl std::io::Read) -> std::io::Result<String> {
    let mut text = String::new();
    let limit = u64::try_from(MAX_LINE).unwrap_or(u64::MAX);
    source.take(limit + 1).read_to_string(&mut text)?;
    if text.len() > MAX_LINE {
        return Err(std::io::Error::other(format!(
            "longer than the {MAX_LINE} bytes a call may be"
        )));
    }
    Ok(text)
}

/// The locator `text` spells in the short form.
fn criteria(text: &str) -> Result<Value, String> {
    let mut locator = Locator::default();
    let mut state = StateFilter::default();
    let mut picked = None;
    let mut in_window = None;
    for Criterion { key, compare, text } in split(text)? {
        let whole = matches!(compare, Compare::Is);
        if !whole && !matches!(key, "name" | "value" | "description") {
            return Err(format!(
                "`{key}` is compared whole: write `{key}=`, not `{key}{}`",
                compare.sign()
            ));
        }
        let needed = || {
            text.clone()
                .filter(|text| !text.is_empty())
                .ok_or_else(|| format!("`{key}` needs a value: `{key}=…`"))
        };
        match key {
            "role" => locator.role = Some(role(&needed()?)?),
            "name" => locator.name = Some(compare.text(needed()?)),
            "value" => locator.value = Some(compare.text(needed()?)),
            "description" => locator.description = Some(compare.text(needed()?)),
            "identifier" => locator.identifier = Some(needed()?),
            "window" => in_window = Some(window(&needed()?)?),
            "checked" => state.checked = Some(checked(text.as_deref())?),
            "disabled" => state.disabled = Some(holds(key, text.as_deref())?),
            "focused" => state.focused = Some(holds(key, text.as_deref())?),
            "expanded" => state.expanded = Some(holds(key, text.as_deref())?),
            "selected" => state.selected = Some(holds(key, text.as_deref())?),
            "root" => locator.root = holds(key, text.as_deref())?,
            "first" | "last" | "nth" => {
                let pick = match (key, text.as_deref()) {
                    ("first", None) => Pick::First,
                    ("last", None) => Pick::Last,
                    ("nth", Some(nth)) => Pick::Nth(
                        nth.parse()
                            .map_err(|_| format!("`nth={nth}` is not an index from 0"))?,
                    ),
                    ("nth", None) => return Err("`nth` needs an index from 0: `nth=2`".into()),
                    _ => return Err(format!("`{key}` takes no value")),
                };
                if picked.replace(pick).is_some() {
                    return Err("a locator picks one match: first, last or nth".into());
                }
            }
            _ => return Err(format!("`{key}` is not a locator's criterion: {CRITERIA}")),
        }
    }
    let mut locator = written(&locator.state(state).pick(picked.unwrap_or_default()));
    if let Some(window) = in_window {
        locator["window"] = window;
    }
    Ok(locator)
}

/// The role spelled `text`, or an error that names the roles nearest it.
fn role(text: &str) -> Result<Role, String> {
    Role::ALL
        .iter()
        .copied()
        .find(|role| role.name() == text.replace('-', "_"))
        .ok_or_else(|| {
            let names: Vec<&str> = Role::ALL.iter().map(|role| role.name()).collect();
            format!("`{text}` is not a role: {}", names.join(", "))
        })
}

fn holds(key: &str, text: Option<&str>) -> Result<bool, String> {
    match text {
        None | Some("true") => Ok(true),
        Some("false") => Ok(false),
        Some(other) => Err(format!("`{key}={other}`: write `{key}` or `{key}=false`")),
    }
}

fn checked(text: Option<&str>) -> Result<CheckedState, String> {
    match text {
        None | Some("true") => Ok(CheckedState::True),
        Some("false") => Ok(CheckedState::False),
        Some("mixed") => Ok(CheckedState::Mixed),
        Some(other) => Err(format!(
            "`checked={other}`: write `checked`, `checked=false` or `checked=mixed`"
        )),
    }
}

/// How a text criterion compares.
#[derive(Clone, Copy)]
enum Compare {
    Is,
    Contains,
    StartsWith,
}

impl Compare {
    const fn sign(self) -> &'static str {
        match self {
            Self::Is => "=",
            Self::Contains => "*=",
            Self::StartsWith => "^=",
        }
    }

    fn text(self, text: String) -> TextMatch {
        match self {
            Self::Is => TextMatch::exact(text),
            Self::Contains => TextMatch::contains(text),
            Self::StartsWith => TextMatch::prefix(text),
        }
    }
}

/// One criterion of the short form: `key`, or `key` compared with `text`.
struct Criterion<'a> {
    key: &'a str,
    compare: Compare,
    text: Option<String>,
}

/// Split the short form at the commas outside quotes.
fn split(text: &str) -> Result<Vec<Criterion<'_>>, String> {
    let mut found = Vec::new();
    let mut rest = text;
    loop {
        let end = rest
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .unwrap_or(rest.len());
        let (key, after) = rest.split_at(end);
        if key.is_empty() {
            return Err(format!(
                "`{text}` is not a locator: write its criteria as `role=button,name=Save`, \
                 or the protocol's JSON"
            ));
        }
        let (compare, after) = [Compare::Is, Compare::Contains, Compare::StartsWith]
            .into_iter()
            .find_map(|compare| Some((Some(compare), after.strip_prefix(compare.sign())?)))
            .unwrap_or((None, after));
        let (value, after) = match (compare, after.strip_prefix('"')) {
            (None, _) => (None, after),
            (Some(_), Some(quoted)) => {
                let (value, after) = unquoted(quoted)
                    .ok_or_else(|| format!("the quote opened after `{key}` is never closed"))?;
                (Some(value), after)
            }
            (Some(_), None) => {
                let end = after.find(',').unwrap_or(after.len());
                (Some(after[..end].to_owned()), &after[end..])
            }
        };
        found.push(Criterion {
            key,
            compare: compare.unwrap_or(Compare::Is),
            text: value,
        });
        rest = match after.strip_prefix(',') {
            Some(next) => next,
            None if after.is_empty() => return Ok(found),
            None => {
                return Err(format!(
                    "`{after}` follows `{key}` with no comma between criteria; a text that \
                     stands alone is written `name=…`"
                ));
            }
        };
    }
}

/// The text up to the closing quote, `\"` and `\\` read as the characters they escape, and what
/// follows it.
fn unquoted(text: &str) -> Option<(String, &str)> {
    let mut read = String::new();
    let mut chars = text.char_indices();
    while let Some((at, c)) = chars.next() {
        match c {
            '"' => return Some((read, &text[at + 1..])),
            '\\' => read.push(chars.next()?.1),
            _ => read.push(c),
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each short form reads as the locator the Rust API builds.
    #[test]
    fn a_locators_short_form_reads_as_the_locator_it_spells() {
        let table = [
            (
                "role=button,name=Save",
                Locator::role(Role::Button).name("Save"),
            ),
            ("role=text-input", Locator::role(Role::TextInput)),
            (
                "name*=av,value^=1,description=Saves",
                Locator::default()
                    .name_matching(TextMatch::contains("av"))
                    .value(TextMatch::prefix("1"))
                    .description(TextMatch::exact("Saves")),
            ),
            (
                r#"name="Save, then \"close\"",window=w3"#,
                Locator::named(r#"Save, then "close""#)
                    .in_window(WindowId::nth(3).expect("3 is a handle's number")),
            ),
            ("name=a=b", Locator::named("a=b")),
            ("identifier=save-button", Locator::identifier("save-button")),
            ("root", Locator::root()),
            ("checked=mixed,disabled=false,focused,nth=2", {
                let mut state = StateFilter::default();
                state.checked = Some(CheckedState::Mixed);
                state.disabled = Some(false);
                state.focused = Some(true);
                Locator::default().state(state).pick(Pick::Nth(2))
            }),
            ("checked,disabled,expanded=false,selected=true,last", {
                let mut state = StateFilter::default();
                state.checked = Some(CheckedState::True);
                state.disabled = Some(true);
                state.expanded = Some(false);
                state.selected = Some(true);
                Locator::default().state(state).pick(Pick::Last)
            }),
            ("checked=false,first", {
                let mut state = StateFilter::default();
                state.checked = Some(CheckedState::False);
                Locator::default().state(state).pick(Pick::First)
            }),
            (
                r#"{"role":"button","pick":"first"}"#,
                Locator::role(Role::Button).pick(Pick::First),
            ),
        ];
        for (text, meant) in table {
            assert_eq!(locator(text), Ok(written(&meant)), "{text}");
        }
    }

    /// A locator that reads two ways, or none, is refused with what to write instead.
    #[test]
    fn a_locator_that_says_nothing_is_refused_with_what_to_write() {
        let table = [
            ("Save", "`Save` is not a locator's criterion"),
            ("Save changes", "written `name=…`"),
            ("", "is not a locator"),
            ("role=button,", "is not a locator"),
            ("role=buttons", "`buttons` is not a role: button, check_box"),
            ("role*=but", "`role` is compared whole"),
            ("name=", "`name` needs a value"),
            ("name", "`name` needs a value"),
            ("name=\"Save", "never closed"),
            ("first,nth=2", "picks one match"),
            ("nth=-1", "not an index from 0"),
            ("nth", "`nth` needs an index from 0"),
            ("last=2", "`last` takes no value"),
            (
                "aria_label=Save",
                "`aria_label` is not a locator's criterion",
            ),
            ("=Save", "is not a locator"),
            ("focused=yes", "write `focused` or `focused=false`"),
            ("window=3", "is not a window"),
            (r#"{"rol":"button"}"#, ""),
        ];
        for (text, says) in table {
            match locator(text) {
                Err(why) => assert!(why.contains(says), "{text}: {why}"),
                // The protocol passes over a field it does not know; the command that takes the
                // locator refuses it.
                Ok(read) => assert_eq!(
                    (text, read),
                    (r#"{"rol":"button"}"#, json!({ "rol": "button" }))
                ),
            }
        }
    }

    #[test]
    fn a_target_is_an_element_a_locator_or_the_protocols_json() {
        let table = [
            ("w3/e12", json!({ "element": "w3/e12" })),
            ("e12", json!({ "element": "e12" })),
            ("w3/e12@7f2m", json!({ "element": "w3/e12@7f2m" })),
            ("w3@7f2m/e12@7f2m", json!({ "element": "w3@7f2m/e12@7f2m" })),
            (
                r#"{"element":"e12@7f2m"}"#,
                json!({ "element": "e12@7f2m" }),
            ),
            (
                "role=button,window=w3@7f2m",
                json!({ "locator": { "role": "button", "window": "w3@7f2m" } }),
            ),
            ("role=button", json!({ "locator": { "role": "button" } })),
            (
                r#"{"point":{"window":"w1","at":{"x":4.0,"y":2.5}}}"#,
                json!({ "point": { "window": "w1", "at": { "x": 4.0, "y": 2.5 } } }),
            ),
        ];
        for (text, meant) in table {
            assert_eq!(target(text), Ok(meant), "{text}");
        }
    }

    #[test]
    fn a_point_and_a_rectangle_are_finite_numbers_joined_by_commas() {
        assert_eq!(point("12, -3.5"), Ok(json!({ "x": 12.0, "y": -3.5 })));
        assert_eq!(
            rect("0,8,100,20"),
            Ok(json!({ "x": 0.0, "y": 8.0, "width": 100.0, "height": 20.0 }))
        );
        for refused in ["", "1", "1,2,3", "1,NaN", "inf,0", "a,b"] {
            assert!(point(refused).is_err(), "{refused}");
        }
        assert!(rect("1,2,3").is_err());
    }

    #[test]
    fn json_is_read_in_place_or_from_a_file_no_longer_than_a_call() {
        let files = tempfile::tempdir().expect("a directory");
        let written = files.path().join("params.json");
        std::fs::write(&written, r#"{"window":"w1"}"#).expect("written");
        assert_eq!(json_text(r#"{"a":1}"#), Ok(json!({ "a": 1 })));
        assert_eq!(
            json_text(&format!("@{}", written.display())),
            Ok(json!({ "window": "w1" }))
        );
        let fits = format!("[]{}", " ".repeat(MAX_LINE - 2));
        std::fs::write(&written, fits).expect("written");
        assert_eq!(json_text(&format!("@{}", written.display())), Ok(json!([])));
        std::fs::write(&written, " ".repeat(MAX_LINE + 1)).expect("written");
        let long = json_text(&format!("@{}", written.display())).expect_err("too long");
        assert!(long.contains("longer than"), "{long}");
        assert!(json_text("@no/such/file").is_err());
    }
}
