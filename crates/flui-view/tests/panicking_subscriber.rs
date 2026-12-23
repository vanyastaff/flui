//! A `tracing` subscriber that panics at one event or span, as an application's own may.

use std::sync::atomic::{AtomicBool, Ordering};

use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id};
use tracing_subscriber::layer::{Context, SubscriberExt};
use tracing_subscriber::{Layer, Registry};

/// Runs `body` under a subscriber that panics once, at the first event or span that `fails_at`
/// accepts. It is asked of an event's message, or its target where it has none, and of a span's
/// name.
pub(crate) fn with_a_subscriber_that_fails_at(
    fails_at: impl Fn(&str) -> bool + Send + Sync + 'static,
    body: impl FnOnce(),
) {
    // Another test's thread may have the event cached as one nobody reads.
    flui_testing::log_capture::disarm_interest_cache();
    let subscriber = Registry::default().with(FailsAt {
        fails_at,
        failed: AtomicBool::new(false),
    });
    tracing::subscriber::with_default(subscriber, body);
}

struct FailsAt<F> {
    fails_at: F,
    failed: AtomicBool,
}

impl<F: Fn(&str) -> bool> FailsAt<F> {
    fn observe(&self, text: &str) {
        let fails = (self.fails_at)(text) && !self.failed.swap(true, Ordering::Relaxed);
        assert!(!fails, "the subscriber fails");
    }
}

impl<S, F> Layer<S> for FailsAt<F>
where
    S: tracing::Subscriber,
    F: Fn(&str) -> bool + Send + Sync + 'static,
{
    fn on_event(&self, event: &tracing::Event<'_>, _: Context<'_, S>) {
        let mut message = Message::default();
        event.record(&mut message);
        self.observe(if message.0.is_empty() {
            event.metadata().target()
        } else {
            &message.0
        });
    }

    fn on_new_span(&self, span: &Attributes<'_>, _: &Id, _: Context<'_, S>) {
        self.observe(span.metadata().name());
    }
}

/// The message of an event.
#[derive(Default)]
struct Message(String);

impl Visit for Message {
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            self.0 = format!("{value:?}");
        }
    }
}
