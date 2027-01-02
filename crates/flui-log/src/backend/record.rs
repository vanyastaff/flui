//! Flattening a `tracing` event's fields into one line of text.
//!
//! Android's logcat and any other line-oriented native sink take a single
//! string, so the structured fields have to be rendered somewhere. This module
//! is compiled on **every** target, not just Android, so its behaviour is
//! covered by tests that run on the ordinary CI host.
//!
//! This renderer holds no privacy opinion: field classification happens
//! upstream in [`super::redact`], which the shipped Android sink sits behind,
//! so a private value arrives here already replaced by the placeholder.

// Only the Android sink renders fields this way in a shipped build; the unit
// tests exercise it on every target. Same reasoning as `logcat.rs`.
#![cfg_attr(
    not(target_os = "android"),
    allow(
        dead_code,
        reason = "compiled on every target so the logic stays testable"
    )
)]

use core::fmt::{Debug, Write as _};

use tracing::field::{Field, Visit};

/// Typical rendered event size; avoids a reallocation for most events.
const DEFAULT_CAPACITY: usize = 128;

/// Separator between the message and the remaining fields.
const MESSAGE_SEPARATOR: &str = " | ";

/// Renders an event's fields as `message | key=value key=value`.
///
/// The `message` field is hoisted to the front regardless of the order the
/// fields arrive in, so a reader scanning logcat sees the sentence first and
/// the correlation fields after it.
#[derive(Debug)]
pub(crate) struct FieldRecorder {
    output: String,
    has_fields: bool,
}

impl FieldRecorder {
    pub(crate) fn new() -> Self {
        Self {
            output: String::new(),
            has_fields: false,
        }
    }

    fn ensure_capacity(&mut self, needed: usize) {
        if self.output.capacity() == 0 {
            self.output.reserve(needed.max(DEFAULT_CAPACITY));
        }
    }

    /// The rendered line, consuming the recorder.
    pub(crate) fn into_string(self) -> String {
        self.output
    }

    /// Borrow the rendered fields without consuming the recorder.
    pub(crate) fn as_str(&self) -> &str {
        &self.output
    }

    /// Append fields that another recorder already rendered.
    pub(crate) fn push_rendered_fields(&mut self, fields: &str) {
        if fields.is_empty() {
            return;
        }
        self.ensure_capacity(fields.len());
        self.begin_field();
        self.output.push_str(fields);
    }

    /// Place the event's message ahead of everything recorded so far.
    pub(crate) fn push_message(&mut self, message: &str) {
        if self.output.is_empty() {
            if !message.is_empty() {
                self.ensure_capacity(message.len());
                self.output.push_str(message);
            }
        } else {
            // Fields arrived first. Prepend rather than rebuild, so the buffer
            // stays the only allocation.
            self.output.insert_str(0, MESSAGE_SEPARATOR);
            self.output.insert_str(0, message);
        }
    }

    /// Append a `name=value` pair with an already-rendered value.
    pub(crate) fn push_field(&mut self, name: &str, value: &str) {
        self.ensure_capacity(name.len() + 1 + value.len());
        self.begin_field();
        // Writing into a String is infallible.
        let _ = write!(self.output, "{name}={value}");
    }

    fn begin_field(&mut self) {
        if self.has_fields {
            self.output.push(' ');
        } else if !self.output.is_empty() {
            // A message is already down and this is the first field, so the
            // two need separating whichever order they arrived in.
            self.output.push_str(MESSAGE_SEPARATOR);
        }
        self.has_fields = true;
    }
}

impl Visit for FieldRecorder {
    /// String values render unquoted — logcat is read by humans, and `Debug`
    /// quoting turns every message into `"…"`.
    fn record_str(&mut self, field: &Field, value: &str) {
        if field.name() == "message" {
            self.push_message(value);
        } else {
            self.push_field(field.name(), value);
        }
    }

    fn record_debug(&mut self, field: &Field, value: &dyn Debug) {
        if field.name() == "message" {
            if self.output.is_empty() {
                self.ensure_capacity(DEFAULT_CAPACITY);
                let _ = write!(self.output, "{value:?}");
            } else {
                self.push_message(&format!("{value:?}"));
            }
        } else {
            self.ensure_capacity(DEFAULT_CAPACITY);
            self.begin_field();
            let _ = write!(self.output, "{}={value:?}", field.name());
        }
    }
}

#[cfg(test)]
mod tests {

    use crate::test_support::capture_rendered_events;

    // --- through a real `tracing` event, so the `Visit` wiring is covered too

    #[test]
    fn a_real_event_renders_message_first_then_its_fields() {
        let rendered = capture_rendered_events(|| {
            tracing::info!(phase = "commit", batch = 7_u64, "frame committed");
        });

        assert_eq!(
            rendered,
            vec!["frame committed | phase=commit batch=7".to_owned()]
        );
    }
}
