//! The application's wake, and when it is called.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::ThreadId;

/// The application's wake: called from any thread when the interface has something to do that the
/// last turn did not count.
///
/// It is not called for what the interface's own thread asks for inside a turn, since the turn
/// answers when the next one is due after all of it, nor once the interface is gone.
pub(crate) struct LoopWake {
    wake: Option<Box<dyn Fn() + Send + Sync>>,
    owner: ThreadId,
    /// Whether the interface's thread is inside a turn. Written by that thread alone, and read by
    /// another only to be left out by the comparison of threads.
    turning: AtomicBool,
    /// Whether the interface is gone: a frame that outlives it wakes nobody.
    retired: AtomicBool,
}

impl LoopWake {
    /// The wake of an interface made on this thread.
    pub(crate) fn new(wake: Option<Box<dyn Fn() + Send + Sync>>) -> Self {
        Self {
            wake,
            owner: std::thread::current().id(),
            turning: AtomicBool::new(false),
            retired: AtomicBool::new(false),
        }
    }

    /// Asks the application for a turn.
    pub(crate) fn wake(&self) {
        // Relaxed: the owner reads what it wrote itself, and another thread's answer does not
        // depend on the value.
        let counted =
            self.turning.load(Ordering::Relaxed) && std::thread::current().id() == self.owner;
        if counted || self.retired.load(Ordering::Acquire) {
            return;
        }
        if let Some(wake) = &self.wake {
            wake();
        }
    }

    /// The interface is gone.
    pub(crate) fn retire(&self) {
        self.retired.store(true, Ordering::Release);
    }

    /// Opens a turn of the interface's thread, which ends when what this returns is
    /// [finished](Turning::finish) or dropped.
    pub(crate) fn turning(self: &Arc<Self>) -> Turning {
        self.turning.store(true, Ordering::Relaxed);
        Turning {
            wake: Arc::clone(self),
            finished: false,
        }
    }
}

/// A turn under way. One that unwinds answers nothing, so the wakes it held back are paid with one
/// at its end.
pub(crate) struct Turning {
    wake: Arc<LoopWake>,
    finished: bool,
}

impl Turning {
    /// The turn has its answer, and nothing it was asked for inside is left out of it.
    pub(crate) fn finish(mut self) {
        self.finished = true;
    }
}

impl Drop for Turning {
    fn drop(&mut self) {
        self.wake.turning.store(false, Ordering::Relaxed);
        if !self.finished {
            self.wake.wake();
        }
    }
}
