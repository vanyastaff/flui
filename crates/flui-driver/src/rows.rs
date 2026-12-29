//! The protocol's method table as a front end reads it: beside each [`MethodRow`], what only a
//! front end that writes a call by hand needs, its documentation, the schemas of its parameters
//! and its answer, what a call does to a hold, whether an image follows the answer, and the text of
//! an answer that is read as lines.
//!
//! `flui drive`'s commands and the `mcp` feature's tools are both read from [`ROWS`], so a
//! method added to the protocol reaches the two with no code of theirs.

use std::any::TypeId;

use flui_protocol::error::ErrorObject;
use flui_protocol::method::{self, Change, Method, MethodRow};
use flui_protocol::session::RunMark;
use flui_protocol::window::Screenshot;
use serde_json::{Value, json};

use crate::trace::HANDLES;

mod arguments;
mod judgement;
mod layout;
pub mod schema;
mod text;

pub(crate) use arguments::COVERED_BY;
#[cfg(all(feature = "mcp", any(unix, windows)))]
pub(crate) use arguments::SINCE;
pub use arguments::{Arguments, qualify_refusal};
pub use judgement::{is_check, unmet};
use schema::{Property, Shape};

/// One method of the table.
#[non_exhaustive]
pub struct Row {
    /// Its wire name, `group.member`.
    pub name: &'static str,
    /// Its documentation, as the table states it.
    pub about: &'static str,
    params_schema: fn() -> Value,
    answer_schema: fn() -> Value,
    change: fn(&Value) -> Result<(Change, Value), String>,
    is_image: fn() -> bool,
    text: fn() -> Option<text::Written>,
}

impl std::fmt::Debug for Row {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Row").field(&self.name).finish()
    }
}

impl Row {
    /// The row named `name` on the wire.
    #[must_use]
    pub fn find(name: &str) -> Option<&'static Self> {
        ROWS.iter().find(|row| row.name == name)
    }

    /// What the protocol says of the method.
    #[must_use]
    pub fn method(&self) -> &'static MethodRow {
        method::find(self.name).expect("BUG: a row of the table is a method of the table")
    }

    /// The JSON schema of its parameters.
    #[must_use]
    pub fn params_schema(&self) -> Value {
        (self.params_schema)()
    }

    /// The JSON schema of what it answers with: its output, or the error object of a refusal.
    #[must_use]
    pub fn answer_schema(&self) -> Value {
        (self.answer_schema)()
    }

    /// What a call with `params` does to the hold the row names, when the caller's lease holds
    /// nothing (ADR-0421 §3), and `params` as the protocol writes what it read of them.
    ///
    /// # Errors
    ///
    /// Why `params` are not the method's.
    fn change(&self, params: &Value) -> Result<(Change, Value), String> {
        (self.change)(params)
    }

    /// Whether it answers with an image, whose PNG follows the answer.
    #[must_use]
    pub fn is_image(&self) -> bool {
        (self.is_image)()
    }

    /// Whether its answer holds elements of a window's tree or entries of the trail, which
    /// [`text`](Self::text) writes as lines.
    #[must_use]
    pub fn is_lines(&self) -> bool {
        (self.text)().is_some()
    }

    /// `answer`, which `run` of the app gave, as text: an element or an entry a line and in at most
    /// `budget` bytes, an element that was cut followed by how much is inside it. `None` when it
    /// holds neither, does not read as the method's answer, or no run of the app gave it.
    #[must_use]
    pub fn text(&self, answer: &Value, run: Option<RunMark>, budget: usize) -> Option<String> {
        let page = text::Page {
            run: run?,
            row: self,
            budget,
        };
        (self.text)()?(answer, page).ok()
    }

    /// Whether the method has the parameter `name`, and it `is` so.
    fn has_param(&self, name: &str, is: impl Fn(&Property<'_>) -> bool) -> bool {
        Shape::root(&self.params_schema())
            .properties()
            .any(|property| property.name == name && is(&property))
    }

    /// Whether a call does nothing but wait for something in the app: it reads, and leaves nothing.
    #[cfg(all(feature = "mcp", any(unix, windows)))]
    pub(crate) fn only_waits(&self) -> bool {
        self.method().group() == "wait"
    }

    /// Whether the method has the parameter `name`.
    #[cfg(all(feature = "mcp", any(unix, windows)))]
    pub(crate) fn takes(&self, name: &str) -> bool {
        self.has_param(name, |_| true)
    }

    /// Whether a call is of one window: a front end names the app's only one where the caller
    /// names none.
    pub(crate) fn needs_window(&self) -> bool {
        self.has_param("window", |window| window.required)
    }

    /// Whether the method's `since` is the number of an entry in a journal of a window, which
    /// says nothing of the run it is of. An entry of the app's trail is a handle, which does.
    pub(crate) fn counts_since(&self) -> bool {
        self.has_param(arguments::SINCE, |since| {
            !since.shape.name.is_some_and(|name| HANDLES.contains(&name))
        })
    }

    /// Writes `window` where `params` need one and name none, and says whether there is such a
    /// place: the method's own `window`, the window of a point, and the window of an element
    /// written as `e12`. With no `window` it only says.
    pub fn name_window(&self, params: &mut Value, window: Option<&str>) -> bool {
        let mut lacking = false;
        let Some(object) = params.as_object_mut() else {
            return false;
        };
        if self.needs_window() && !object.contains_key("window") {
            lacking = true;
            if let Some(window) = window {
                object.insert("window".to_owned(), Value::from(window));
            }
        }
        let mut complete = |place: &mut Value| {
            let Some(element) = place.as_str().filter(|element| !element.contains('/')) else {
                return;
            };
            lacking = true;
            if let Some(window) = window {
                *place = Value::from(format!("{window}/{element}"));
            }
        };
        if let Some(element) = object.get_mut("element") {
            complete(element);
        }
        for target in ["target", "to"] {
            if let Some(element) = object.get_mut(target).and_then(|it| it.get_mut("element")) {
                complete(element);
            }
        }
        for target in ["target", "to"] {
            let point = object
                .get_mut(target)
                .and_then(|it| it.get_mut("point"))
                .and_then(Value::as_object_mut)
                .filter(|point| !point.contains_key("window"));
            if let Some(point) = point {
                lacking = true;
                if let Some(window) = window {
                    point.insert("window".to_owned(), Value::from(window));
                }
            }
        }
        lacking
    }
}

/// The schema of an answer of type `T`: an object that is `T` or the error object. MCP's
/// handshake revisions want an output schema's root to say `object`, which every output is.
fn answer_schema<T: schemars::JsonSchema>() -> Value {
    let mut generator = schemars::SchemaGenerator::default();
    let output = generator.subschema_for::<T>();
    let error = generator.subschema_for::<ErrorObject>();
    json!({
        "type": "object",
        "anyOf": [output, error],
        "$defs": generator.take_definitions(true),
    })
}

macro_rules! rows {
    ($(
        $(#[doc = $doc:literal])*
        $ty:ident = $name:literal, $served:ident $(($scope:ident))?, $effect:ident,
            $($leaves:ident)+, $tier:ident, $params:ty => $output:ty;
    )+) => {
        /// Every method, in the table's order.
        pub static ROWS: &[Row] = &[$(
            Row {
                name: $name,
                about: concat!($($doc, "\n"),*),
                params_schema: || schemars::schema_for!($params).to_value(),
                answer_schema: answer_schema::<$output>,
                change: |params| {
                    let params = serde_json::from_value::<$params>(params.clone())
                        .map_err(|error| error.to_string())?;
                    let as_read = serde_json::to_value(&params).map_err(|error| error.to_string())?;
                    Ok((<method::$ty as Method>::change(&params, None), as_read))
                },
                is_image: || TypeId::of::<$output>() == TypeId::of::<Screenshot>(),
                text: text::of::<$output>,
            }
        ),+];
    };
}

flui_protocol::for_each_method!(rows);

#[cfg(test)]
mod tests {
    use super::*;

    /// Each wait is made by a front end over a connection that it opens for it, as one that observes,
    /// and closes behind it: what the call would act on or leave there is lost.
    #[cfg(all(feature = "mcp", any(unix, windows)))]
    #[test]
    fn a_wait_reads_and_leaves_nothing() {
        let waits = ROWS.iter().filter(|row| row.only_waits());
        let waits: Vec<&MethodRow> = waits.map(Row::method).collect();
        assert!(waits.len() >= 3, "{waits:?}");
        for wait in waits {
            assert!(!wait.effect.changes_app(), "{wait:?}");
            assert_eq!(wait.leaves, method::Leaves::Nothing, "{wait:?}");
        }
    }

    /// A call that names no window names the app's one wherever the protocol wants it, and one
    /// that names a window keeps it.
    #[test]
    fn a_call_that_names_no_window_is_given_the_apps_one() {
        let table = [
            ("window.list", json!({}), json!({})),
            ("wait.settled", json!({}), json!({ "window": "w4" })),
            (
                "wait.settled",
                json!({ "window": "w2" }),
                json!({ "window": "w2" }),
            ),
            (
                "element.drag_to",
                json!({ "target": { "element": "e5" }, "to": { "point": { "at": { "x": 1, "y": 2 } } } }),
                json!({
                    "target": { "element": "w4/e5" },
                    "to": { "point": { "window": "w4", "at": { "x": 1, "y": 2 } } },
                }),
            ),
            (
                "element.actionability",
                json!({ "element": "w1/e5" }),
                json!({ "element": "w1/e5" }),
            ),
            (
                "element.tap",
                json!({ "target": { "locator": { "role": "button" } } }),
                json!({ "target": { "locator": { "role": "button" } } }),
            ),
        ];
        for (method, written, sent) in table {
            let row = Row::find(method).expect("a method of the table");
            let mut params = written.clone();
            let lacked = row.name_window(&mut params, None);
            assert_eq!(params, written, "asking changes nothing");
            assert_eq!(lacked, written != sent, "{method} {written}");
            row.name_window(&mut params, Some("w4"));
            assert_eq!(params, sent, "{method}");
        }
    }
}
