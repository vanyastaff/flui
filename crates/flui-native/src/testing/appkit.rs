//! The AppKit host under test: its event loop, run by hand on the main
//! thread where a test harness stands in for `MacOSPlatform::run`.

use std::time::{Duration, Instant};

use objc2::MainThreadMarker;
use objc2_app_kit::{NSApplication, NSEventMask};
use objc2_foundation::{NSDate, NSDefaultRunLoopMode};

use crate::host::Host;
use crate::owner::apple::MacOSLoop;
use crate::platform::HostPlatform;

/// How long one wait for an event lasts, so the loop looks at its deadline
/// between events.
const EVENT_WAIT: Duration = Duration::from_millis(20);

/// Run AppKit for `span`: the events it delivers, the main queue the owner
/// lane posts to, and the animations a mode change plays.
///
/// What `MacOSPlatform::run` does on each turn of its loop, for a test that
/// owns the main thread instead. The application must have finished
/// launching.
///
/// # Panics
/// When called off the main thread, the only thread AppKit runs its event
/// loop on.
pub fn run_for(span: Duration) {
    let mtm = MainThreadMarker::new()
        .expect("`testing::appkit::run_for` is called on the main thread, where AppKit runs");
    let app = NSApplication::sharedApplication(mtm);
    #[expect(
        unsafe_code,
        reason = "`NSDefaultRunLoopMode` is a Foundation extern static"
    )]
    // SAFETY: Foundation defines the constant and the loader initialises it
    // before any Rust code runs; nothing writes it afterwards.
    let mode = unsafe { NSDefaultRunLoopMode };
    let deadline = Instant::now() + span;
    while Instant::now() < deadline {
        let until = NSDate::dateWithTimeIntervalSinceNow(EVENT_WAIT.as_secs_f64());
        if let Some(event) = app.nextEventMatchingMask_untilDate_inMode_dequeue(
            NSEventMask::Any,
            Some(&until),
            mode,
            true,
        ) {
            app.sendEvent(&event);
        }
    }
}

/// Give the owner of `platform` its turns from [`run_for`], as `MacOSPlatform::run` does from its
/// loop: until then what a window put off for its owner's next turn waits. No application handler
/// is bound, so its questions go unanswered.
///
/// # Panics
/// When the turn that work already waits for cannot be posted.
pub fn serve_turns<H: Host<Loop = MacOSLoop>>(platform: &HostPlatform<H>) {
    (platform.owner().loop_control.owner_signal.start()).expect("the main queue takes a turn");
}
