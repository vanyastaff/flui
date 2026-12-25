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

/// What the app answered, a property for each field of `answer`.
pub(crate) fn answer(answer: &Value) -> Vec<Property> {
    let text = |value: &Value| match value {
        Value::String(text) => cut(text.clone()),
        value => cut(value.to_string()),
    };
    match answer {
        Value::Null => Vec::new(),
        Value::Object(fields) => fields
            .iter()
            .map(|(name, value)| Property::new(&cut(name.clone()), text(value)))
            .collect(),
        value => vec![Property::new("answer", text(value))],
    }
}

/// The most characters that are shown of one text of a trace.
const LONGEST: usize = 500;

/// `text` up to where it gets too long to be read, or to be laid out while a person goes along the
/// trace: the tree of a window is an answer too.
pub(crate) fn cut(text: String) -> String {
    match text.char_indices().nth(LONGEST) {
        Some((cut, _)) => format!("{}… {} bytes in all", &text[..cut], text.len()),
        None => text,
    }
}

fn seconds(time: Duration) -> String {
    if time < Duration::from_secs(1) {
        format!("{} ms", time.as_millis())
    } else {
        format!("{:.2} s", time.as_secs_f64())
    }
}
