//! The application's share of the loop's execution services: one
//! cancellation node that every task and worker the application spawns hangs
//! under, and the count of the jobs still holding it.
//!
//! The loop's pools outlive an application in a development restart
//! (ADR-0393 §4), so the pools' root signal cannot end one application's
//! work. The service registry, which the application's scope owns, holds
//! this node instead: retiring the application closes it, which refuses every
//! later spawn of the earlier application's [`TaskSpawner`] clones, cancels
//! each of its tasks and workers whoever holds their handles, and waits by a
//! deadline for the jobs already running.
//!
//! [`TaskSpawner`]: super::TaskSpawner

use std::sync::Arc;

use flui_foundation::sync::{CrossThreadCondvar, CrossThreadMutex, WaitEnd};
use flui_runtime::execution::SpawnError;
use tokio_util::sync::CancellationToken;
use web_time::Instant;

use super::CancellationSignal;

/// The node the registry owns. Dropping it does not cancel: the registry
/// closes it on purpose, and the loop's root reaches it at the loop's exit.
#[derive(Debug)]
pub(super) struct ApplicationWork {
    work_state: Arc<WorkState>,
}

/// A spawner's reference to the node it spawns under.
#[derive(Clone, Debug)]
pub(super) struct WorkRef {
    work_state: Arc<WorkState>,
}

/// A job's hold on the node, taken as the job starts and released as it
/// returns; the node counts the job running in between.
#[derive(Debug)]
pub(super) struct Running {
    work_state: Arc<WorkState>,
}

#[derive(Debug)]
struct WorkState {
    /// A child of the loop's root, so the loop's exit cancels it too.
    token: CancellationToken,
    state: CrossThreadMutex<State>,
    idle: CrossThreadCondvar,
}

#[derive(Debug, Default)]
struct State {
    /// Set before the token is cancelled, under the lock, so a job that
    /// enters after the close cannot be missed by the join.
    closed: bool,
    running: usize,
}

impl ApplicationWork {
    /// A node under the loop's `root`.
    pub(super) fn child_of(root: &CancellationToken) -> Self {
        Self {
            work_state: Arc::new(WorkState {
                token: root.child_token(),
                state: CrossThreadMutex::new(State::default()),
                idle: CrossThreadCondvar::new(),
            }),
        }
    }

    pub(super) fn work_ref(&self) -> WorkRef {
        WorkRef {
            work_state: Arc::clone(&self.work_state),
        }
    }

    /// Whether [`Self::close_and_join`] ran, or the loop's root was
    /// cancelled.
    pub(super) fn is_closed(&self) -> bool {
        self.work_state.token.is_cancelled()
    }

    /// Refuse every later spawn, cancel every task and worker spawned under
    /// this node, and wait until `by` for the jobs still running. Returns
    /// how many were still running at `by`: a compute job that does not
    /// check its cancellation runs on past it. A job a pool still holds
    /// queued never starts, so it is not waited for, and what it captured
    /// drops when the pool drops it. A started job that only the joining
    /// thread can drive (an executor whose queue the owner thread drains)
    /// is waited for until `by` and counted.
    pub(super) fn close_and_join(&self, by: Instant) -> usize {
        self.work_state.state.lock().closed = true;
        // Outside the lock: cancelling wakes the IO lane's futures, and an
        // executor that polls a woken future in place drops its `Running`
        // here, which takes the lock.
        self.work_state.token.cancel();
        let mut state = self.work_state.state.lock();
        while state.running > 0 {
            if self.work_state.idle.wait_until(&mut state, by) == WaitEnd::TimedOut {
                break;
            }
        }
        state.running
    }
}

impl WorkRef {
    /// Whether the node takes a new job: the registry has not closed it and
    /// the loop's root is not cancelled. Read under the state lock.
    fn is_open(&self, state: &State) -> bool {
        !state.closed && !self.work_state.token.is_cancelled()
    }

    /// Refuse a new job once the node is closed.
    pub(super) fn check_open(&self) -> Result<(), SpawnError> {
        if !self.is_open(&self.work_state.state.lock()) {
            return Err(SpawnError::ShuttingDown);
        }
        Ok(())
    }

    /// A starting job's hold on the node; `None` once the node is closed,
    /// when the job does not run.
    pub(super) fn enter(&self) -> Option<Running> {
        let mut state = self.work_state.state.lock();
        if !self.is_open(&state) {
            return None;
        }
        state.running += 1;
        Some(Running {
            work_state: Arc::clone(&self.work_state),
        })
    }

    /// A new signal under the node: a task's, a worker's.
    pub(super) fn signal(&self) -> CancellationSignal {
        CancellationSignal::child_of(&self.work_state.token)
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let mut state = self.work_state.state.lock();
        state.running -= 1;
        if state.running == 0 {
            self.work_state.idle.notify_all();
        }
    }
}
