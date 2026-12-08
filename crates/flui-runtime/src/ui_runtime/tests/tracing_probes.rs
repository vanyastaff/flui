//! Runs a test body under a thread-default `tracing` subscriber that may itself panic, which
//! `flui_testing::log_capture::capture` cannot host.

/// Runs `body` with `subscriber` as this thread's default. The interest cache is disarmed
/// first (`flui_testing::log_capture::disarm_interest_cache`), so a callsite first hit by
/// another thread without a subscriber does not hide the event.
pub(super) fn with_subscriber<R>(
    subscriber: impl tracing::Subscriber + Send + Sync + 'static,
    body: impl FnOnce() -> R,
) -> R {
    flui_testing::log_capture::disarm_interest_cache();
    tracing::subscriber::with_default(subscriber, body)
}
