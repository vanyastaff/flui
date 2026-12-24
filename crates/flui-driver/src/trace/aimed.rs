//! What the commands of a trace were aimed at: their window, and the locators a trace holds for the
//! elements they name by handle (ADR-0497 §3): a handle is the run's, and its locator finds the element
//! in another.

use std::borrow::Cow;

use flui_protocol::tree::{ElementRef, WindowId};
use serde_json::{Value, json};

use super::format::CommandRow;
use super::handles::WireSchema;
use super::reader::Trace;
use super::step::Step;

/// The elements a call to `method` with `params` acts on by their handles, each with the place of
/// its target in `params`, as a JSON pointer.
pub(crate) fn elements(
    schema: &WireSchema,
    method: &str,
    params: &Value,
) -> Vec<(String, ElementRef)> {
    let places = schema.targets(method, params).into_iter();
    places
        .filter_map(|place| {
            let element = element(params.pointer(&place)?)?;
            Some((place, element))
        })
        .collect()
}

/// The window `value` names, itself or by the handle of an element in it: the parameters of a call to
/// `method`, or its answer where `is_answer`.
pub(crate) fn window(
    schema: &WireSchema,
    method: &str,
    is_answer: bool,
    value: &Value,
) -> Option<WindowId> {
    let mut handles = schema.handles(method, is_answer, value).into_iter();
    handles.find_map(|place| {
        let handle = value.pointer(&place)?.as_str()?;
        let of_element = || Some(handle.parse::<ElementRef>().ok()?.window);
        handle.parse().ok().or_else(of_element)
    })
}

/// The element that `target`, or the answer of an act, names by its handle.
fn element(target: &Value) -> Option<ElementRef> {
    target.get("element")?.as_str()?.parse().ok()
}

impl CommandRow {
    /// The parameters with each element whose locator `takes` accepts named by it, looked for in the
    /// window its handle names; those the trace holds no locator for stay named by their handles.
    pub(super) fn with_locators(
        &self,
        takes: impl Fn(ElementRef, &Value) -> bool,
    ) -> Cow<'_, Value> {
        let mut params = Cow::Borrowed(&self.params);
        for (place, locator) in &self.locators {
            let handle = self.params.pointer(place).and_then(element);
            let Some(element) = handle.filter(|&element| takes(element, locator)) else {
                continue;
            };
            let mut locator = locator.clone();
            if let Some(fields) = locator.as_object_mut() {
                fields.insert("window".to_owned(), json!(element.window));
            }
            if let Some(target) = params.to_mut().pointer_mut(place) {
                *target = json!({ "locator": locator });
            }
        }
        params
    }
}

impl Trace {
    /// The element `step` was about: the one its answer says it found, or else the one the command
    /// names by its handle. None for a command of a window, and for a locator that found none.
    #[must_use]
    pub fn element_of(&self, step: &Step<'_>) -> Option<ElementRef> {
        let CommandRow { method, params, .. } = step.command;
        let answer = step.result.and_then(|result| result.ok.as_ref());
        answer.and_then(element).or_else(|| {
            let schema = WireSchema::of_the_protocol();
            let named = elements(schema, method, params).into_iter().next()?;
            Some(named.1)
        })
    }
}
