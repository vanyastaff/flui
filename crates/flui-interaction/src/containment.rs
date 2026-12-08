//! Panic containment for synchronous dispatch phases.
//!
//! A pointer route, a recognizer and the binding each run user code in phases
//! whose mandatory cleanup must finish before a failure propagates. Each phase
//! runs under [`caught`] or [`catch`], and the dispatch folds the phases'
//! failures into one [`FirstPanic`] with [`keep_first`] (ADR-0281): the first
//! is resumed once the cleanup is done, a later one is reported and discarded
//! under containment. A value withdrawn after a caught failure is still
//! destroyed, with its destructor under containment ([`drop_contained`],
//! ADR-0281 §3).

pub(crate) use flui_foundation::panic::{CaughtPanic, FirstPanic, catch, drop_contained};

/// Run one synchronous dispatch phase and hold its panic, if it has one.
pub(crate) fn caught(run: impl FnOnce()) -> FirstPanic {
    let mut failure = FirstPanic::new();
    let _: Option<()> = failure.contain(run);
    failure
}

/// Fold the failure of the phase named `phase` into `first`. The earliest
/// failure stays and is resumed after mandatory cleanup; a later one cannot
/// replace it: it is destroyed under containment (ADR-0281 §2), then
/// reported.
pub(crate) fn keep_first(
    first: &mut FirstPanic,
    later: impl Into<FirstPanic>,
    phase: &'static str,
) {
    let later: FirstPanic = later.into();
    if !later.is_held() {
        return;
    }
    if !first.is_held() {
        first.absorb(later);
        return;
    }
    drop(later);
    // A tracing subscriber is user code too: one that panics is contained,
    // and its own failure is not reported again.
    drop(caught(|| {
        tracing::error!(
            phase,
            "dispatch phase panicked after an earlier phase; only the first panic is resumed"
        );
    }));
}
