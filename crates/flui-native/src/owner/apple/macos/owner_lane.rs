//! Shared "owner lane" machinery for the macOS backend.
//!
//! The owner lane is the single serialization point every thread-affine AppKit
//! call must travel through: the AppKit main thread's dispatch queue for
//! production instances, and one process-wide serial dispatch queue for test
//! instances (test processes never pump the AppKit main thread, so the main
//! queue there would never drain and `exec_sync` would block forever). Routing
//! onto the same lane the rest of the process already serializes on puts FLUI
//! on exactly the serialization AppKit's main-thread convention implies.
//!
//! # Hazards
//!
//! A cross-thread call **blocks** the caller on the owner lane until the
//! operation completes. Two residual hazards follow.
//!
//! - **Un-drained lane stall** — a worker calling onto a main-lane owner
//!   before the AppKit main run loop has started servicing the main queue
//!   (`[NSApp run]`) blocks until it does; `exec_sync` gives no timeout. Do
//!   not call through a main-lane owner from a background thread before
//!   `Platform::run`.
//! - **Cross-lane reentrancy deadlock** — a block executing ON a lane that
//!   dispatches to a DIFFERENT lane and back deadlocks (the second lane's
//!   worker waits on the first, which waits on the second). The reentrancy
//!   probe rescues only same-lane nesting, and the `is_main` shortcut rescues
//!   only **main-lane** instances — never nest across lanes.
//!
//! The reentrancy probe compares the lane queue's ADDRESS, so each lane is one
//! queue for the process: [`owner_queue`] is GCD's main queue, a static of
//! libdispatch's own, and the test lane (`test_owner_queue`, under
//! `#[cfg(test)]`) is created once and kept in a static. A queue created per
//! call would break the identity comparison.

use block2::RcBlock;
use dispatch2::{
    DispatchObject, DispatchRetained, DispatchSource, DispatchTime, dispatch_source_timer_flags_t,
};
use flui_foundation::panic::{CaughtPanic, catch};

use crate::owner::panic_boundary::{AfterPanic, os_entry};

/// The production owner lane: the dispatch queue bound to the AppKit main
/// thread. Calls from other threads are dispatched here synchronously.
pub(crate) fn owner_queue() -> &'static dispatch2::DispatchQueue {
    dispatch2::DispatchQueue::main()
}

/// The test-instance owner lane: one process-wide serial queue shared by every
/// test instance. `cargo test` never pumps the AppKit main thread, so
/// [`owner_queue`] there would deadlock; a serial queue serializes owner-lane
/// traffic exactly as the main lane does for production. Every test instance
/// routes through this same lane so test traffic never straddles lanes.
#[cfg(test)]
pub(crate) fn test_owner_queue() -> &'static dispatch2::DispatchQueue {
    static Q: std::sync::OnceLock<dispatch2::DispatchRetained<dispatch2::DispatchQueue>> =
        std::sync::OnceLock::new();
    // No attribute is a serial queue.
    Q.get_or_init(|| dispatch2::DispatchQueue::new("flui.owner-lane.test", None))
}

thread_local! {
    /// The owner lane the current thread is executing a block on, if any —
    /// recorded by [`OnOwnerQueueGuard`]. GCD pools worker threads across
    /// queues, so a sticky flag would route a later call on a reused thread
    /// off-lane; the guard's `Drop` clears the marker when the block returns.
    static ON_OWNER_QUEUE: std::cell::Cell<Option<*const dispatch2::DispatchQueue>> =
        const { std::cell::Cell::new(None) };
}

/// Reentrancy probe: is the current thread executing a block ON `owner`'s
/// lane? The marker is the lane identity itself — the owner queue's address —
/// so this can tell "on THIS instance's lane" from "on some other lane a
/// reused worker thread last ran". All production instances share [`owner_queue`]
/// and all test instances share `test_owner_queue` (a `#[cfg(test)]` sibling,
/// absent from non-test doc builds, hence the plain-font reference), so the
/// probe is exact for every instance of either kind.
pub(super) fn on_owner_queue(owner: &'static dispatch2::DispatchQueue) -> bool {
    ON_OWNER_QUEUE.with(std::cell::Cell::get) == Some(std::ptr::from_ref(owner))
}

/// RAII reentrancy marker: marks the current thread as executing a block on
/// the owner lane. The `Drop` clears the marker only if it is still this
/// guard's own owner — a nested block on a different lane overwrites it, and
/// it is that block's own guard, which runs after this one, that clears it.
///
/// That mechanism is a rescue for SAME-lane nesting only, and the limitation is
/// deliberate: a block on lane B entered inline inside a block on lane A
/// overwrites the marker with B; B's guard clears it to `None`, and A's guard —
/// seeing `None`, not A — cannot restore it, so a later nested
/// `exec_on_owner(A)` on that thread misses the probe and dispatches, a
/// self-deadlock. Never nest across lanes; the `is_main` shortcut rescues only
/// main-lane instances.
struct OnOwnerQueueGuard {
    owner: *const dispatch2::DispatchQueue,
}

impl OnOwnerQueueGuard {
    fn new(owner: &'static dispatch2::DispatchQueue) -> Self {
        let owner = std::ptr::from_ref(owner);
        ON_OWNER_QUEUE.with(|on_lane| on_lane.set(Some(owner)));
        OnOwnerQueueGuard { owner }
    }
}

impl Drop for OnOwnerQueueGuard {
    fn drop(&mut self) {
        ON_OWNER_QUEUE.with(|on_lane| {
            if on_lane.get() == Some(self.owner) {
                on_lane.set(None);
            }
        });
    }
}

/// Is the calling thread the owner thread — i.e. would [`exec_on_owner`] run
/// `f` directly instead of dispatching it?
///
/// The routing predicate lives here once: `exec_on_owner` decides with it, and
/// the AppKit-messaging bodies assert with it, so an assert cannot drift from
/// the decision it checks.
///
/// What it promises, exactly: the caller is on the lane (the reentrancy probe
/// above), or the owner is the OS main queue and the caller is the OS main
/// thread — `exec_on_owner`'s inline arm, which deliberately covers a main
/// thread that never entered the lane. It is not a claim that a guard was
/// installed; `on_owner_queue` is that, and is strictly narrower.
pub(crate) fn on_owner_thread(
    owner: &'static dispatch2::DispatchQueue,
    owner_is_main: bool,
) -> bool {
    on_owner_queue(owner) || (owner_is_main && objc2::MainThreadMarker::new().is_some())
}

/// Run `f` ON the owner lane.
///
/// When the caller is already executing on the lane (the reentrancy probe), or
/// the owner is the main queue and the caller is on the OS main thread, `f`
/// runs directly with no dispatch. From any other thread `f` is dispatched
/// synchronously to the owner queue and the caller blocks until it completes.
/// `f`'s result travels back across the thread boundary, so it must be `Send`;
/// callers must never capture a raw Objective-C `id` into `f` for exactly that
/// reason.
#[cfg(test)]
pub(crate) fn exec_on_owner<R: Send>(
    owner: &'static dispatch2::DispatchQueue,
    owner_is_main: bool,
    f: impl FnOnce() -> R + Send,
) -> R {
    if on_owner_thread(owner, owner_is_main) {
        f()
    } else {
        // Dispatch invokes the closure through an `extern "C"` trampoline
        // with no panic catch, so the closure is an OS entry: `f`'s own panic
        // is caught inside it and replayed on the caller once `exec_sync`
        // returns. Only the guard could panic outside that catch, and it is
        // infallible (`Cell::set`); were it to, the lane's state is torn and
        // the process ends.
        // `exec_sync` returns once the closure has run, so the slot the
        // closure fills is read only after its write.
        let mut result = None;
        let slot = &mut result;
        owner.exec_sync(move || {
            os_entry("the owner lane", (), AfterPanic::Abort, move || {
                let _guard = OnOwnerQueueGuard::new(owner);
                let ran = catch(f);
                *slot = Some(ran);
            });
        });
        match result.expect("BUG: exec_sync returns after its closure ran") {
            Ok(value) => value,
            Err(failure) => failure.raise(),
        }
    }
}

/// Run `f` ON the owner lane, asynchronously, under the reentrancy guard and
/// panic shield.
///
/// Unlike [`exec_on_owner`] this NEVER BLOCKS the caller: `f` is dispatched
/// with `Queue::exec_async` and the function returns immediately, and `f` runs
/// on a later turn of the lane, after the caller's frame has unwound. That is
/// what its callers want: a teardown tail that must not hang window close
/// (`MacOSWindow`'s `Drop`), a redraw request moved out of a display pass, a
/// held mode change planned once AppKit has finished the notification it is
/// in, and the lifecycle deliveries of the loop control.
///
/// If the lane is not servicing (pre-`run`, or the run loop is gone), `f`
/// simply never runs and is dropped WITH ITS CAPTURES — which is exactly why
/// `f` must be `'static` and own its state, and why a caller hands it only
/// work that may lapse with the loop. `f` runs under the
/// [`OnOwnerQueueGuard`] and runs inside `os_entry` (the GCD `exec_async`
/// trampoline is `extern "C"` with no panic catch, the same hazard
/// `exec_on_owner`'s shield exists for); a caught panic is logged here —
/// fire-and-forget has no caller frame to resume to.
pub(crate) fn exec_async_on_owner(
    owner: &'static dispatch2::DispatchQueue,
    f: impl FnOnce() + Send + 'static,
) {
    // The guard is installed before the body runs, so `on_owner_queue` reports
    // on-lane for the body's lifetime; the boundary wraps both before any
    // unwind could cross GCD's extern-"C" `exec_async` trampoline frames. A
    // caught panic is logged there and swallowed: fire-and-forget has no
    // caller frame to resume.
    owner.exec_async(move || {
        os_entry(
            "a deferred owner-lane turn",
            (),
            AfterPanic::Answer(|()| ()),
            move || {
                let _guard = OnOwnerQueueGuard::new(owner);
                f();
            },
        );
    });
}

/// Run `f` on the owner lane after `delay`, fire-and-forget, under the same
/// boundary and on-lane guard as [`exec_async_on_owner`].
///
/// A delay past what a dispatch time counts (about 292 years of nanoseconds)
/// is a time that never comes: `f` is dropped at once, as it would be with the
/// loop, rather than handed to GCD with a time it cannot represent.
pub(crate) fn exec_after_on_owner(
    owner: &'static dispatch2::DispatchQueue,
    delay: std::time::Duration,
    f: impl FnOnce() + Send + 'static,
) {
    let Ok(when) = dispatch2::DispatchTime::try_from(delay) else {
        tracing::debug!(
            ?delay,
            "an owner-lane task past the dispatch time range lapsed"
        );
        return;
    };
    // `after` answers no error: it cannot refuse the work.
    let _ = owner.after(when, move || {
        os_entry(
            "a delayed owner-lane turn",
            (),
            AfterPanic::Answer(|()| ()),
            move || {
                let _guard = OnOwnerQueueGuard::new(owner);
                f();
            },
        );
    });
}

/// A timer of the owner lane: it fires once at the time it was last set to, and the system
/// neither puts that off nor joins it with others. A task of [`exec_after_on_owner`] may run a
/// millisecond late or more, which is much of the time a frame has before its refresh.
pub(crate) struct LaneTimer(DispatchRetained<DispatchSource>);

impl LaneTimer {
    /// A timer that runs `fires` on `owner`, under the same boundary and on-lane guard as
    /// [`exec_async_on_owner`]; not set.
    pub(crate) fn new(
        owner: &'static dispatch2::DispatchQueue,
        fires: impl Fn() + Send + 'static,
    ) -> Self {
        // SAFETY: the type is the system's own timer source, which reads no handle, and the
        // mask is that type's one flag.
        let source = unsafe {
            DispatchSource::new(
                (&raw const dispatch2::_dispatch_source_type_timer).cast_mut(),
                0,
                usize::try_from(dispatch_source_timer_flags_t::DISPATCH_TIMER_STRICT.0)
                    .expect("BUG: a flag of one bit fits"),
                Some(owner),
            )
        };
        let handler = RcBlock::new(move || {
            os_entry(
                "an owner-lane timer",
                (),
                AfterPanic::Answer(|()| ()),
                || {
                    let _guard = OnOwnerQueueGuard::new(owner);
                    fires();
                },
            );
        });
        // SAFETY: Dispatch copies the block, which takes and answers nothing, and what it
        // captures may go to the lane's thread.
        unsafe { source.set_event_handler_with_block(RcBlock::as_ptr(&handler)) };
        let timer = Self(source);
        timer.set_at(DispatchTime::FOREVER);
        timer.0.activate();
        timer
    }

    /// Fire once after `delay`, in place of the time set before. A delay past what a dispatch
    /// time counts never comes.
    pub(crate) fn set(&self, delay: std::time::Duration) {
        self.set_at(DispatchTime::try_from(delay).unwrap_or(DispatchTime::FOREVER));
    }

    fn set_at(&self, at: DispatchTime) {
        self.0.set_timer(at, DispatchTime::FOREVER.0, 0);
    }
}

impl Drop for LaneTimer {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

/// Cleanup is best effort if a user destructor panics. Isolate each resource
/// group so remaining windows and the quit notification still get their turn.
/// A step's panic payload is discarded under containment (ADR-0281), so a
/// payload whose destructor panics does not end the cleanup either.
///
/// Answers whether `body` ran to its end, for a step whose failure changes
/// what the next one may do.
pub(crate) fn run_cleanup_guarded(body: impl FnOnce()) -> bool {
    match catch(body) {
        Ok(()) => true,
        Err(failure) => {
            report_contained_panic(failure);
            false
        }
    }
}

pub(super) fn report_contained_panic(failure: CaughtPanic) {
    // Diagnostics must not introduce a second unwind if an installed subscriber
    // also panics during teardown; both payloads are destroyed under
    // containment (ADR-0281).
    drop(failure);
    drop(catch(|| {
        tracing::error!("contained panic in AppKit lifecycle callback or cleanup");
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A timer fires on the lane, once, at the time it was set to last.
    /// Red-check: leave the time set before in place, and it fires at once.
    #[test]
    fn a_lane_timer_fires_once_at_the_time_set_last() {
        use std::time::{Duration, Instant};

        let owner = test_owner_queue();
        let (fired, fires) = std::sync::mpsc::channel();
        let timer = LaneTimer::new(owner, move || {
            let _ = fired.send((on_owner_queue(owner), Instant::now()));
        });
        let began = Instant::now();
        timer.set(Duration::from_millis(5));
        timer.set(Duration::from_millis(40));
        let (on_lane, at) = fires
            .recv_timeout(Duration::from_secs(10))
            .expect("the timer fires");
        assert!(on_lane);
        assert!(at - began >= Duration::from_millis(40));
        assert!(
            fires.recv_timeout(Duration::from_millis(60)).is_err(),
            "once"
        );
    }

    #[test]
    fn exec_on_owner_routes_off_lane_calls_onto_the_lane() {
        let owner = test_owner_queue();
        // The routed body observes the on-lane marker within the SAME block that
        // executes it, so the witness never relies on a serial queue preserving
        // a thread across dispatches. The routing contract is LANE MEMBERSHIP,
        // not thread identity: a body running under the lane guard is serialized
        // against every other block on that lane.
        let handle =
            std::thread::spawn(move || exec_on_owner(owner, false, || on_owner_queue(owner)));
        let on_lane = handle
            .join()
            .expect("routed call must finish without panicking");
        // Deliberately NOT asserting a different thread than the spawner: modern
        // libdispatch executes an uncontended `dispatch_sync` to a serial queue
        // INLINE on the calling thread (`_dispatch_lane_barrier_sync_invoke_and_
        // complete`, observed on this machine), so thread identity is not the
        // routing contract for a serial lane. The on-lane marker is the stable
        // and sufficient proof: a non-routing `exec_on_owner` (body invoked with
        // no lane guard) leaves it unset and fails here.
        assert!(
            on_lane,
            "the routed body must observe the owner-lane marker: exec_on_owner must run its \
             body only under the lane guard, never bare on the caller"
        );
    }
}
