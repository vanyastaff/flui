//! The result of one entry of a Router's stack, which the entry owns and no
//! page does (ADR-0443 §6): the page that shows the entry may be a shell of
//! several, be placed after the push, or be placed again by another `Outlet`.

use crate::navigator::result::{Completer, RouteResult};
use crate::navigator::route::AnyResult;

/// What a [`push_for_result`](super::RouterHandle::push_for_result) waits for:
/// completed as it drops, once its entry has left the stack, with the value
/// the entry's page was popped with, if there was one.
pub(super) trait EntryResult {
    /// Keep `value` for the completion. Gives it back when the push asked for
    /// another type: a redirect sent it to a page that returns this one.
    fn give(&mut self, value: AnyResult) -> Option<AnyResult>;
}

/// An [`EntryResult`] for a push that asked for a `T`.
struct Pending<T> {
    completer: Completer<T>,
    value: Option<T>,
}

impl<T: 'static> EntryResult for Pending<T> {
    fn give(&mut self, value: AnyResult) -> Option<AnyResult> {
        match value.downcast() {
            Ok(value) => {
                let earlier = self.value.replace(value);
                debug_assert!(earlier.is_none(), "BUG: an entry is popped once");
                earlier.map(AnyResult::new)
            }
            Err(value) => Some(value),
        }
    }
}

impl<T> Drop for Pending<T> {
    fn drop(&mut self) {
        self.completer.complete(self.value.take());
    }
}

/// An entry's half of a result, and the half a push returns.
pub(super) fn pending<T: 'static>() -> (Box<dyn EntryResult>, RouteResult<T>) {
    let (completer, result) = Completer::new();
    let entry = Pending {
        completer,
        value: None,
    };
    (Box::new(entry), result)
}
