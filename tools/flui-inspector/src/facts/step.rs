//! What a step of a trace says about itself, as a person reads it.

use std::time::Duration;

use serde_json::Value;

use super::Property;
use crate::recording::Step;

/// When `step` was sent, from the trace's start.
pub(crate) fn at(step: &Step) -> String {
    seconds(step.at)
}

/// How long `step` took.
pub(crate) fn took(step: &Step) -> String {
    step.took.map_or_else(
        || "never answered".to_owned(),
        |took| format!("took {}", seconds(took)),
    )
}

/// When `step` was sent and how long it took.
pub(crate) fn times(step: &Step) -> Vec<Property> {
    let took = step.took.map(|took| Property::new("took", seconds(took)));
    let took = took.unwrap_or_else(|| Property::new("answer", "never came"));
    vec![Property::new("sent at", at(step)), took]
}

/// `step` in one line.
pub(crate) fn summary(step: &Step) -> String {
    let failed = if step.failure.is_some() {
        ", failed"
    } else {
        ""
    };
    format!("Step {}: {}, {}{failed}", step.seq, step.words, took(step))
}

/// What the app answered `step`, a property for each of its fields.
pub(crate) fn answer(step: &Step) -> Vec<Property> {
    match &step.answer {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Object(fields)) => fields
            .iter()
            .map(|(name, value)| Property::new(name, text(value)))
            .collect(),
        Some(value) => vec![Property::new("answer", text(value))],
    }
}

/// The most characters of an answer that are shown: a tree of a window is as long as it likes, and
/// stands beside the step itself.
const LONGEST: usize = 500;

/// `value` as a person reads it, cut where it is long.
fn text(value: &Value) -> String {
    let whole = match value {
        Value::String(text) => text.clone(),
        value => value.to_string(),
    };
    match whole.char_indices().nth(LONGEST) {
        Some((cut, _)) => format!("{}… {} bytes in all", &whole[..cut], whole.len()),
        None => whole,
    }
}

fn seconds(time: Duration) -> String {
    if time < Duration::from_secs(1) {
        format!("{} ms", time.as_millis())
    } else {
        format!("{:.2} s", time.as_secs_f64())
    }
}
