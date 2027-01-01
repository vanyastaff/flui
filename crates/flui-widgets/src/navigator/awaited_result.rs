//! A result somebody waits for, claimed from what owned it as that leaves the
//! stack: a popup's route, or an entry of a Router (ADR-0443 §6).

use super::result::{Completer, ResultType, RouteResult};
use super::route::{AnyResult, RouteId};

/// The write half of a [`RouteResult`], its type erased: it completes as it
/// drops, with the value it was given, if any. The drop wakes the task that
/// waits, so it runs with nothing borrowed.
pub(crate) trait AwaitedResult {
    /// Keep `value` for the completion. Gives it back when the result is of
    /// another type.
    fn give(&mut self, value: AnyResult) -> Option<AnyResult>;
}

struct PendingResult<T> {
    completer: Completer<T>,
    value: Option<T>,
}

impl<T: 'static> AwaitedResult for PendingResult<T> {
    fn give(&mut self, value: AnyResult) -> Option<AnyResult> {
        match value.downcast() {
            Ok(value) => {
                let earlier = self.value.replace(value);
                debug_assert!(earlier.is_none(), "BUG: a result is given one value");
                earlier.map(AnyResult::new)
            }
            Err(value) => Some(value),
        }
    }
}

impl<T> Drop for PendingResult<T> {
    fn drop(&mut self) {
        self.completer.complete(self.value.take());
    }
}

/// An owner's half of a result, and the half a push returns.
pub(crate) fn awaited<T: 'static>() -> (Box<dyn AwaitedResult>, RouteResult<T>) {
    let (completer, result) = Completer::new();
    (claimed(completer), result)
}

/// `completer`, taken from the route that owned it.
pub(super) fn claimed<T: 'static>(completer: Completer<T>) -> Box<dyn AwaitedResult> {
    Box::new(PendingResult {
        completer,
        value: None,
    })
}

/// What a route leaves with: its value, and who waits for it. The flush that
/// takes the route off hands it out, the scopes of its page hear the value, and
/// the result completes once the navigator has settled.
pub(crate) struct LeavingResult {
    /// The route that left.
    pub(crate) route: RouteId,
    /// The type its `Output` is.
    pub(crate) expected: ResultType,
    /// `None` when the result completed already, as its navigator unmounted.
    /// Before `value`, so a value nobody takes drops after the result ends.
    pub(crate) awaited: Option<Box<dyn AwaitedResult>>,
    /// What it was popped with, or the route's own fallback.
    pub(crate) value: Option<AnyResult>,
}

impl LeavingResult {
    /// Give the value to whoever awaits it, leaving what nobody took in
    /// `value`. The result completes as `awaited` drops.
    pub(crate) fn give(&mut self) {
        if let Some(awaited) = &mut self.awaited {
            self.value = self.value.take().and_then(|value| awaited.give(value));
        }
    }
}

/// One a panic cut off from its delivery still completes with its value.
impl Drop for LeavingResult {
    fn drop(&mut self) {
        self.give();
    }
}

impl std::fmt::Debug for LeavingResult {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LeavingResult")
            .field("route", &self.route)
            .field("expected", &self.expected)
            .field("value", &self.value)
            .finish_non_exhaustive()
    }
}
