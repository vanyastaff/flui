//! Runs a test body under a thread-default `tracing` subscriber that may itself panic, which
//! `flui_testing::log_capture::capture` cannot host.

/// Runs `body` with `subscriber` as this thread's default, with callsite interest rebuilt so a
/// callsite first hit by another thread without a subscriber does not hide the event.
pub(super) fn with_subscriber<R>(
    subscriber: impl tracing::Subscriber + Send + Sync + 'static,
    body: impl FnOnce() -> R,
) -> R {
    let _second = tracing::Dispatch::new(tracing::subscriber::NoSubscriber::default());
    let result = tracing::subscriber::with_default(subscriber, || {
        tracing::callsite::rebuild_interest_cache();
        body()
    });
    tracing::callsite::rebuild_interest_cache();
    result
}
