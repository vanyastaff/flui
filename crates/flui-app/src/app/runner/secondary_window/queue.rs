//! The loop's secondary-window requests between owner turns, held by
//! `AppRuntime` (ADR-0083 §3: `APP_RUNTIME` is the runner's one thread-local
//! cell).
//!
//! No method runs code the queue does not own while a cell is borrowed: a
//! caller takes the entries out, then polls, installs, replies or drops them.

use std::cell::{Cell, RefCell};
use std::sync::Arc;

use super::{PendingCompletion, PendingOpen};

/// Secondary-window opens still resolving and resolved windows awaiting
/// installation, with the flag that keeps their drain from re-entering.
///
/// Desktop only, like the open family it serves: its entries name
/// `WindowPolicy`, which `secondary_window` imports under that cfg alone, so
/// a narrower cfg here names an import Android and wasm32 do not have.
#[derive(Default)]
pub(in crate::app) struct SecondaryWindowQueue {
    polling: Cell<bool>,
    /// Loop-owned requests. Each finite drain removes settled entries and
    /// returns only unresolved requests here.
    opens: RefCell<Vec<PendingOpen>>,
    /// Resolved windows awaiting installation after UI runtime checkout
    /// clears. Polling never installs inline; both policies share this
    /// completion path.
    completions: RefCell<Vec<PendingCompletion>>,
}

impl SecondaryWindowQueue {
    pub(super) fn push_open(&self, open: PendingOpen) {
        self.opens.borrow_mut().push(open);
    }

    pub(super) fn take_opens(&self) -> Vec<PendingOpen> {
        std::mem::take(&mut *self.opens.borrow_mut())
    }

    /// Removes the open `request_id` names, for the caller to drop once the
    /// borrow is released.
    pub(super) fn remove_open(&self, request_id: &Arc<()>) -> Option<PendingOpen> {
        let mut opens = self.opens.borrow_mut();
        let position = opens
            .iter()
            .position(|open| Arc::ptr_eq(&open.request_id, request_id))?;
        Some(opens.remove(position))
    }

    pub(super) fn push_completion(&self, completion: PendingCompletion) {
        self.completions.borrow_mut().push(completion);
    }

    pub(super) fn take_completions(&self) -> Vec<PendingCompletion> {
        std::mem::take(&mut *self.completions.borrow_mut())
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
