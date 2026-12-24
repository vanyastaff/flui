//! What a command of a trace was, in words: `element.tap button "Buy"` where its parameters are a
//! dozen lines of JSON.

use std::fmt::Write as _;

use flui_protocol::locator::{Locator, Target};
use flui_protocol::tree::{ElementRef, WindowId};
use flui_protocol::wait::Condition;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

use super::format::CommandRow;
use super::reader::Trace;

/// The parameters that say what a command is about, which need no name before them.
const SUBJECTS: [&str; 4] = ["target", "locator", "element", "condition"];

impl Trace {
    /// `command` as a person reads it: its method, the element it is aimed at or what it waits for,
    /// then its other parameters by name, as in `element.tap button "Buy" (e12), count: 2`.
    ///
    /// An element named by its handle is told by the locator the trace holds of it as well, and a
    /// window only where it is another than the one the trace began in. A text the application or
    /// the caller wrote is quoted, its control characters escaped; the method's name is as the trace
    /// has it.
    #[must_use]
    pub fn in_words(&self, command: &CommandRow) -> String {
        let home = self.header().window.and_then(|window| window.id);
        let mut words = command.method.clone();
        let Some(params) = command.params.as_object() else {
            return words;
        };
        let is_home = |name: &str, value: &Value| {
            name == "window" && home.is_some_and(|home| read::<WindowId>(value) == Some(home))
        };
        let subject = SUBJECTS.into_iter().find(|name| params.contains_key(*name));
        let others = params.keys().map(String::as_str);
        let others = others.filter(|name| Some(*name) != subject);
        for name in subject.into_iter().chain(others) {
            let value = &params[name];
            let is_empty = value.is_null() || value.as_object().is_some_and(Map::is_empty);
            if is_empty || is_home(name, value) {
                continue;
            }
            let of_handle = command.locators.get(&format!("/{name}"));
            let value = value_in_words(name, value, of_handle, home);
            let _ = if subject == Some(name) {
                write!(words, " {value}")
            } else if words.len() == command.method.len() {
                write!(words, " {name}: {value}")
            } else {
                write!(words, ", {name}: {value}")
            };
        }
        words
    }
}

/// The value of the parameter `name`: a target, a locator or a condition in words, anything else as
/// its JSON.
fn value_in_words(
    name: &str,
    value: &Value,
    of_handle: Option<&Value>,
    home: Option<WindowId>,
) -> String {
    if let Some(mut target) = read::<Target>(value) {
        match &mut target {
            Target::Element(element) => return element_in_words(*element, of_handle, home),
            Target::Locator(locator) => leave_out(home, locator),
            _ => {}
        }
        return target.to_string();
    }
    match name {
        "element" => {
            if let Some(element) = read::<ElementRef>(value) {
                return element_in_words(element, of_handle, home);
            }
        }
        "window" => {
            if let Some(window) = read::<WindowId>(value) {
                return window.to_string();
            }
        }
        "locator" => {
            if let Some(mut locator) = read::<Locator>(value) {
                leave_out(home, &mut locator);
                return locator.to_string();
            }
        }
        "condition" => {
            if let Some(mut condition) = read::<Condition>(value) {
                leave_out_of_condition(home, &mut condition);
                return condition.to_string();
            }
        }
        _ => {}
    }
    value.to_string()
}

/// An element by what it is where the trace knows, and by its handle.
fn element_in_words(
    element: ElementRef,
    of_handle: Option<&Value>,
    home: Option<WindowId>,
) -> String {
    let handle = if Some(element.window) == home {
        element.element.to_string()
    } else {
        element.to_string()
    };
    match of_handle.and_then(read::<Locator>) {
        Some(locator) => format!("{locator} ({handle})"),
        None => handle,
    }
}

/// Takes the window `home` out of `locator`, which says nothing where every command is of it.
fn leave_out(home: Option<WindowId>, locator: &mut Locator) {
    if locator.window == home {
        locator.window = None;
    }
    for inner in [&mut locator.within, &mut locator.has]
        .into_iter()
        .flatten()
    {
        leave_out(home, inner);
    }
}

fn leave_out_of_condition(home: Option<WindowId>, condition: &mut Condition) {
    match condition {
        Condition::Appears(locator) | Condition::Gone(locator) => leave_out(home, locator),
        Condition::Matches { locator, .. } => leave_out(home, locator),
        Condition::All(conditions) | Condition::Any(conditions) => {
            for condition in conditions {
                leave_out_of_condition(home, condition);
            }
        }
        _ => {}
    }
}

fn read<T: DeserializeOwned>(value: &Value) -> Option<T> {
    T::deserialize(value).ok()
}
