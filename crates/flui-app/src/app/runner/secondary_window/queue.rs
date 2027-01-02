//! The loop's windows awaiting installation between owner turns, held by
//! `AppRuntime` (ADR-0083 §3: `APP_RUNTIME` is the runner's one thread-local
//! cell).
//!
//! No method runs code the queue does not own while a cell is borrowed: a
//! caller takes the entries out, then installs, answers or drops them.

use std::cell::{Cell, RefCell};

use super::PendingCompletion;

/// Windows whose native open resolved and that await installation, with the
/// flag that keeps their drain from re-entering.
#[derive(Default)]
pub(in crate::app) struct SecondaryWindowQueue {
    polling: Cell<bool>,
    /// Resolved windows awaiting installation after UI runtime checkout
    /// clears.
    completions: RefCell<Vec<PendingCompletion>>,
}

impl SecondaryWindowQueue {
    pub(super) fn push_completion(&self, completion: PendingCompletion) {
        self.completions.borrow_mut().push(completion);
    }

    pub(super) fn take_completions(&self) -> Vec<PendingCompletion> {
        std::mem::take(&mut *self.completions.borrow_mut())
    }

    pub(in crate::app) fn has_pending(&self) -> bool {
        self.completions
            .try_borrow()
            .is_ok_and(|pending| !pending.is_empty())
    }

    /// Marks a drain as running, or `None` when one already is: a drain the
    /// current one reaches through user code returns at once.
    pub(super) fn begin_polling(&self) -> Option<PollingGuard<'_>> {
        (!self.polling.replace(true)).then_some(PollingGuard(&self.polling))
    }
}

/// A running drain; dropping it, on unwind too, lets the next one start.
pub(super) struct PollingGuard<'queue>(&'queue Cell<bool>);

impl Drop for PollingGuard<'_> {
    fn drop(&mut self) {
        self.0.set(false);
    }
}
