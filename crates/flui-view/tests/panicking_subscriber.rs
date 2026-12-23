//! A `tracing` subscriber that panics at one event, as an application's own may.

use std::sync::atomic::{AtomicBool, Ordering};

use tracing::field::{Field, Visit};
use tracing_subscriber::layer::{Context, SubscriberExt};
use tracing_subscriber::{Layer, Registry};

/// Runs `body` under a subscriber that panics once, at the first event whose message `fails_at`
/// accepts.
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

impl<S, F> Layer<S> for FailsAt<F>
where
    S: tracing::Subscriber,
    F: Fn(&str) -> bool + Send + Sync + 'static,
{
    fn on_event(&self, event: &tracing::Event<'_>, _: Context<'_, S>) {
        let mut message = Message::default();
        event.record(&mut message);
        let fails = (self.fails_at)(&message.0) && !self.failed.swap(true, Ordering::Relaxed);
        assert!(!fails, "the subscriber fails");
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
