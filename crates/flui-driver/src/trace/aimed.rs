//! The locators a trace holds for the elements its commands were aimed at by handle (ADR-0497 §3): a
//! handle is the run's, and its locator finds the element in another.

use std::borrow::Cow;

use flui_protocol::tree::ElementRef;
use serde_json::{Value, json};

use super::format::CommandRow;
use super::handles::WireSchema;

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

/// The element `target` names by its handle.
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
