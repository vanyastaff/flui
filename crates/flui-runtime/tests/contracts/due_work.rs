//! The wake a runtime asks its loop for and the work it says is due are one answer: a runner that
//! woke for a deadline and finds nothing due skips the frame, and the same deadline wakes it again
//! at once.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use flui_foundation::MonotonicClock as _;
use flui_platform::HapticFeedback;
use flui_platform::haptics::{HapticOutcome, HapticRequest, HapticTiming};

use crate::unseen_runtime::Hosted;

/// A haptic queued for a frame that is never presented is due work at the wake its deadline
/// brings, and the frame that serves it leaves neither.
///
/// Red-check: count a haptic's delivery alone as due, and the wake finds nothing to do.
/// ```diff
/// src/ui_runtime/frame_clock.rs
/// -        self.visit_turn_deadlines(&mut |_, at| due = due || now >= at);
/// ```
#[test]
fn a_haptic_past_its_deadline_is_due_work_at_its_wake() {
    let mut host = Hosted::new();
    let haptics = host
        .runtime
        .widgets()
        .with_build_owner(|owner| owner.capabilities().haptics.clone())
        .expect("the presentation installs its haptics");
    let heard = Rc::new(RefCell::new(Vec::new()));
    let hears = Rc::clone(&heard);
    let _observer = haptics.observe(move |_, outcome| hears.borrow_mut().push(outcome));
    let asked = haptics.perform(
        HapticFeedback::Drop,
        HapticRequest::new(HapticTiming::FramePresented),
    );
    assert!(matches!(asked, HapticOutcome::Queued(_)), "{asked:?}");
    assert!(!host.runtime.has_pending_due_work(), "not before its time");

    let wake = host.runtime.next_wake().expect("its deadline wakes");
    host.clock
        .advance(wake.saturating_duration_since(host.clock.now()));
    assert!(host.runtime.has_pending_due_work(), "at the wake it asked");
    host.frame();
    assert_eq!(*heard.borrow(), [HapticOutcome::Suppressed]);
    assert!(!host.runtime.has_pending_due_work(), "served");
    let now = host.clock.now();
    assert!(
        host.runtime.next_wake().is_none_or(|at| at > now),
        "and the loop sleeps"
    );
}

/// One deadline that came is due work whichever others are still to come.
///
/// Red-check: let the last deadline of the enumeration answer alone, and the task that sleeps
/// longer hides the haptic.
/// ```diff
/// src/ui_runtime/frame_clock.rs
/// -        self.visit_turn_deadlines(&mut |_, at| due = due || now >= at);
/// +        self.visit_turn_deadlines(&mut |_, at| due = now >= at);
/// ```
#[test]
fn a_later_deadline_hides_no_due_one() {
    let mut host = Hosted::new();
    let driver = host.runtime.owner_frame().async_driver();
    let sleep = driver.timer().sleep(Duration::from_secs(3600));
    let _task = driver.spawn_local(Box::pin(sleep));
    host.frame();
    let asleep = host.runtime.next_wake().expect("the task's deadline");
    assert!(!host.runtime.has_pending_due_work(), "not before its time");

    let haptics = host
        .runtime
        .widgets()
        .with_build_owner(|owner| owner.capabilities().haptics.clone())
        .expect("the presentation installs its haptics");
    let _ = haptics.perform(
        HapticFeedback::Drop,
        HapticRequest::new(HapticTiming::FramePresented),
    );
    let wake = host.runtime.next_wake().expect("the haptic's deadline");
    assert!(wake < asleep, "premise: the haptic comes first");
    host.clock
        .advance(wake.saturating_duration_since(host.clock.now()));
    assert!(host.runtime.has_pending_due_work(), "the haptic is due");
}
