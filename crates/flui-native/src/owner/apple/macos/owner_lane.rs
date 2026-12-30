//! The owner lane of the macOS backend: the AppKit main thread's dispatch queue.
//!
//! What runs on the main thread already holds its windows and messages AppKit directly, which
//! their types prove (`!Send`, `MainThreadMarker`). The lane is how anything else gets there, and
//! how work leaves the frame it is asked for in: a task runs on a later turn of the main run loop.
//! Nothing here waits for the lane, so no caller can block on a loop that does not turn.

use block2::RcBlock;
use dispatch2::{
    DispatchObject, DispatchQueue, DispatchRetained, DispatchSource, DispatchTime,
    dispatch_source_timer_flags_t,
};
use flui_foundation::panic::{CaughtPanic, catch};

use crate::owner::panic_boundary::{AfterPanic, os_entry};

/// Run `f` on a later turn of the owner lane, contained.
///
/// It never blocks the caller, and `f` runs after the caller's frame has unwound. That is
/// what its callers want: a teardown tail that must not hang window close
/// (`MacOSWindow`'s `Drop`), a redraw request moved out of a display pass, a
/// held mode change planned once AppKit has finished the notification it is
/// in, and the lifecycle deliveries of the loop control.
///
/// If the lane is not servicing (pre-`run`, or the run loop is gone), `f`
/// simply never runs and is dropped with its captures, which is why
/// `f` must be `'static` and own its state, and why a caller hands it only
/// work that may lapse with the loop. A panic is logged: no caller's frame is left to resume it.
pub(crate) fn exec_async_on_owner(f: impl FnOnce() + Send + 'static) {
    DispatchQueue::main().exec_async(move || {
        os_entry(
            "a deferred owner-lane turn",
            (),
            AfterPanic::Answer(|()| ()),
            f,
        );
    });
}

/// Run `f` on the owner lane after `delay`, under the same boundary as [`exec_async_on_owner`].
///
/// A delay past what a dispatch time counts (about 292 years of nanoseconds)
/// is a time that never comes: `f` is dropped at once, as it would be with the
/// loop, rather than handed to GCD with a time it cannot represent.
pub(crate) fn exec_after_on_owner(delay: std::time::Duration, f: impl FnOnce() + Send + 'static) {
    let Ok(when) = DispatchTime::try_from(delay) else {
        tracing::debug!(
            ?delay,
            "an owner-lane task past the dispatch time range lapsed"
        );
        return;
    };
    // `after` answers no error: it cannot refuse the work.
    let _ = DispatchQueue::main().after(when, move || {
        os_entry(
            "a delayed owner-lane turn",
            (),
            AfterPanic::Answer(|()| ()),
            f,
        );
    });
}

/// A timer of the owner lane: it fires once at the time it was last set to, and the system
/// neither puts that off nor joins it with others. A task of [`exec_after_on_owner`] may run a
/// millisecond late or more, which is much of the time a frame has before its refresh.
pub(crate) struct LaneTimer(DispatchRetained<DispatchSource>);

impl LaneTimer {
    /// A timer that runs `fires` on the owner lane, under the same boundary as
    /// [`exec_async_on_owner`]; not set.
    pub(crate) fn new(fires: impl Fn() + Send + 'static) -> Self {
        Self::on(DispatchQueue::main(), fires)
    }

    fn on(queue: &DispatchQueue, fires: impl Fn() + Send + 'static) -> Self {
        // SAFETY: the type is the system's own timer source, which reads no handle, and the
        // mask is that type's one flag.
        let source = unsafe {
            DispatchSource::new(
                (&raw const dispatch2::_dispatch_source_type_timer).cast_mut(),
                0,
                usize::try_from(dispatch_source_timer_flags_t::DISPATCH_TIMER_STRICT.0)
                    .expect("BUG: a flag of one bit fits"),
                Some(queue),
            )
        };
        let handler = RcBlock::new(move || {
            os_entry(
                "an owner-lane timer",
                (),
                AfterPanic::Answer(|()| ()),
                || {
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

    /// A timer fires on its queue, once, at the time it was set to last. The queue is the test's
    /// own: the test harness turns no main run loop.
    ///
    /// Red-check: fire at once whatever the delay.
    /// ```diff macos
    /// src/owner/apple/macos/owner_lane.rs
    /// -        self.set_at(DispatchTime::try_from(delay).unwrap_or(DispatchTime::FOREVER));
    /// +        let _ = delay;
    /// +        let at = DispatchTime::try_from(std::time::Duration::ZERO);
    /// +        self.set_at(at.unwrap_or(DispatchTime::FOREVER));
    /// ```
    #[test]
    fn a_lane_timer_fires_once_at_the_time_set_last() {
        use std::time::{Duration, Instant};

        // No attribute is a serial queue.
        let queue = DispatchQueue::new("flui.lane-timer.test", None);
        let (fired, fires) = std::sync::mpsc::channel();
        let timer = LaneTimer::on(&queue, move || {
            let _ = fired.send(Instant::now());
        });
        let began = Instant::now();
        timer.set(Duration::from_millis(5));
        timer.set(Duration::from_millis(40));
        let at = fires
            .recv_timeout(Duration::from_secs(10))
            .expect("the timer fires");
        assert!(at - began >= Duration::from_millis(40));
        assert!(
            fires.recv_timeout(Duration::from_millis(60)).is_err(),
            "once"
        );
    }
}
