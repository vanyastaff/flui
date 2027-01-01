//! The warnings a decode logs on `flui.painting`, by message, for the tests that
//! hold a refusal to say so once.

use std::sync::Arc;

/// Records the message of each warning on `flui.painting`. A subscriber is shared
/// with whichever thread logs, so its record is a cross-thread lock.
#[derive(Default)]
#[expect(
    clippy::disallowed_types,
    reason = "a tracing subscriber is `Sync`, so the test's record of what it hears is locked; no text path code runs under it"
)]
struct PaintingWarnings {
    messages: flui_foundation::sync::CrossThreadMutex<Vec<String>>,
}

impl tracing::Subscriber for PaintingWarnings {
    fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
        metadata.target() == "flui.painting" && *metadata.level() == tracing::Level::WARN
    }

    fn new_span(&self, _span: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }

    fn record(&self, _span: &tracing::span::Id, _values: &tracing::span::Record<'_>) {}

    fn record_follows_from(&self, _span: &tracing::span::Id, _follows: &tracing::span::Id) {}

    fn event(&self, event: &tracing::Event<'_>) {
        /// The event's message.
        struct Message(String);
        impl tracing::field::Visit for Message {
            fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
                if field.name() == "message" {
                    self.0 = format!("{value:?}");
                }
            }
        }
        let mut message = Message(String::new());
        event.record(&mut message);
        self.messages.lock().push(message.0);
    }

    fn enter(&self, _span: &tracing::span::Id) {}

    fn exit(&self, _span: &tracing::span::Id) {}
}

/// What `work` returned and the message of each warning it logged on
/// `flui.painting`, in order.
pub(crate) fn warnings_during<R>(work: impl FnOnce() -> R) -> (Vec<String>, R) {
    let warnings = Arc::new(PaintingWarnings::default());
    let result = tracing::subscriber::with_default(Arc::clone(&warnings), || {
        // Interest cached by an earlier dispatcher would hide this one.
        tracing::callsite::rebuild_interest_cache();
        work()
    });
    let messages = std::mem::take(&mut *warnings.messages.lock());
    (messages, result)
}
