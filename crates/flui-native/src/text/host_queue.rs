//! The queue a text-store host keeps for requests made while it is inside a
//! call into a store.
//!
//! A store's callbacks (its observer, its lock grants) are application code,
//! and they may ask the host to focus another field or end a composition while
//! the host is still on the stack under them. The host cannot apply such a
//! request then: it would re-enter state the outer call holds. Every backend
//! counts its calls into a store with [`HostQueue::enter`], queues what arrives
//! meanwhile with [`HostQueue::defer`], and applies the queue once the outermost
//! call returns ([`HostQueue::next`]). Both owners of a queue, `mirror_host` and
//! TSF (ADR-0142), keep the first failure an operation raises.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;

#[cfg(test)]
mod tests;

/// The requests a host queued while inside a store call, in order.
pub(crate) struct HostQueue<Op> {
    depth: Cell<u32>,
    pending: RefCell<VecDeque<Op>>,
}

/// One call into a store, counted until it ends, unwinding included. The
/// queue is never drained from here: the host drains it explicitly, after the
/// call's body.
#[must_use = "the call is counted only while the guard lives"]
pub(crate) struct StoreCallGuard<'a>(&'a Cell<u32>);

impl Drop for StoreCallGuard<'_> {
    fn drop(&mut self) {
        self.0.set(self.0.get().saturating_sub(1));
    }
}

impl<Op> HostQueue<Op> {
    pub(crate) const fn new() -> Self {
        Self {
            depth: Cell::new(0),
            pending: RefCell::new(VecDeque::new()),
        }
    }

    /// A call into a store starts: requests queue until the guard drops.
    pub(crate) fn enter(&self) -> StoreCallGuard<'_> {
        let depth = self
            .depth
            .get()
            .checked_add(1)
            .expect("BUG: store calls nest deeper than u32::MAX");
        self.depth.set(depth);
        StoreCallGuard(&self.depth)
    }

    /// Run `body` while queueing reentrant ops, then drain all queued ops via
    /// `drain` once the outermost entry exits (even if `body` unwinds).
    #[cfg_attr(
        not(any(target_os = "android", test)),
        expect(dead_code, reason = "used by Android IME host and queue tests")
    )]
    pub(crate) fn enter_and_drain<R>(&self, body: impl FnOnce() -> R, drain: impl FnOnce()) -> R {
        let mut failure = flui_foundation::panic::FirstPanic::new();
        let out = {
            let _entered = self.enter();
            failure.contain(body)
        };
        if !self.is_entered() {
            failure.contain(drain);
        }
        failure.resume();
        out.expect("BUG: body returned None without recording a panic")
    }

    /// Whether the host is inside a call into a store.
    pub(crate) fn is_entered(&self) -> bool {
        self.depth.get() > 0
    }

    /// Queue `op` while the host is inside a store call; give it back when it
    /// is not, for the caller to apply now.
    pub(crate) fn defer(&self, op: Op) -> Option<Op> {
        if self.is_entered() {
            self.pending.borrow_mut().push_back(op);
            None
        } else {
            Some(op)
        }
    }

    /// Queue `op` whatever the depth: the next drain applies it.
    #[cfg(windows)]
    pub(crate) fn push(&self, op: Op) {
        self.pending.borrow_mut().push_back(op);
    }

    /// Hold the queue borrowed, so a request made meanwhile panics: how a test
    /// fails a host operation inside a call.
    #[cfg(all(windows, test))]
    pub(crate) fn hold(&self) -> std::cell::Ref<'_, VecDeque<Op>> {
        self.pending.borrow()
    }

    /// The next queued request, once no store call is running; `None` while
    /// one is, so a request a drained one queues waits for its turn.
    pub(crate) fn next(&self) -> Option<Op> {
        if self.is_entered() {
            return None;
        }
        self.pending.borrow_mut().pop_front()
    }

    /// The newest queued request `pick` answers for.
    pub(crate) fn newest<T>(&self, pick: impl FnMut(&Op) -> Option<T>) -> Option<T> {
        self.pending.borrow().iter().rev().find_map(pick)
    }
}
