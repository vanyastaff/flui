//! Registry nesting, muting and owner retirement through public handles.

use flui_animation::__runtime::VsyncDriver;
use flui_animation::{
    Animation, AnimationController, AnimationStatus, MotionClock, Vsync, VsyncRegistrationError,
};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

fn a_muted_ancestor_starves_an_unmuted_descendant() {
    let driver = VsyncDriver::new();
    let outer = driver.vsync();
    let middle = Vsync::new();
    let inner = Vsync::new();
    outer.attach_child(&middle).unwrap();
    middle.attach_child(&inner).unwrap();
    let owner = AnimationController::builder(Duration::from_secs(1)).build_on(Some(&inner));
    let c = owner.controller();
    let run = c.forward().unwrap();
    middle.set_muted(true);
    assert!(!inner.is_muted() && !inner.is_advancing() && outer.is_advancing());
    let mut clock = MotionClock::new();
    driver.tick_all(&clock.frame(Duration::ZERO));
    driver.tick_all(&clock.frame(Duration::from_millis(500)));
    assert_eq!(
        c.value(),
        0.0,
        "an enabled descendant cannot bypass a muted ancestor"
    );
    assert!(run.is_pending());
    middle.set_muted(false);
    assert!(inner.is_advancing());
    driver.tick_all(&clock.frame(Duration::from_secs(1)));
    driver.tick_all(&clock.frame(Duration::from_millis(1400)));
    assert!(
        (c.value() - 0.4).abs() < 1e-6,
        "the first eligible frame anchors the run"
    );
}

fn a_cyclic_nesting_is_refused() {
    let driver = VsyncDriver::new();
    let outer = driver.vsync();
    let inner = Vsync::new();
    outer.attach_child(&inner).unwrap();
    assert_eq!(
        inner.attach_child(outer),
        Err(VsyncRegistrationError::WouldCycle)
    );
    assert_eq!(
        outer.attach_child(outer),
        Err(VsyncRegistrationError::WouldCycle)
    );
    driver.tick_all(&MotionClock::new().frame(Duration::ZERO));
}

fn a_listener_may_unregister_from_inside_tick_all() {
    let driver = VsyncDriver::new();
    let vsync = driver.vsync();
    let owner = AnimationController::builder(Duration::from_millis(100)).build_on(Some(vsync));
    let c = owner.controller().clone();
    let slot = Rc::new(RefCell::new(Some(owner)));
    let retiring = Rc::downgrade(&slot);
    let _subscription = c.listen_status(Rc::new(move |status| {
        if status == AnimationStatus::ForwardSettled {
            let slot = retiring.upgrade().expect("logical owner is live");
            let owner = slot.borrow_mut().take();
            drop(owner);
        }
    }));
    let run = c.forward().unwrap();
    let mut clock = MotionClock::new();
    driver.tick_all(&clock.frame(Duration::ZERO));
    driver.tick_all(&clock.frame(Duration::from_millis(200)));
    assert!(
        slot.borrow().is_none(),
        "the completion listener retired its owner"
    );
    assert!(vsync.is_empty(), "retirement withdrew the registry seat");
    assert!(
        run.is_complete(),
        "owner retirement preserves the completed run"
    );
}

/// Whoever listens to the pace is told of each change of whether runs move with the frame clock,
/// wherever above it the change is made, and of nothing else; one that fails keeps no other from it.
/// A change of the clock is told at the next tick, for which its caller hears that one is owed, since
/// the clocks of an application change where no user code may run.
///
/// Red-check: leave the word out of `tick_all_with_recovery`, `set_muted` or `attach_child`, tell of
/// the clock in `set_real_time`, or stop the round at the first failure.
/// ```diff
/// src/vsync.rs
/// -        self.tell_pace_due(retirement);
/// ```
/// ```diff
/// src/vsync.rs
/// -        self.tell_pace(&mut retirement.scope());
/// ```
/// ```diff
/// src/vsync.rs
/// -        let told = !retirement.has_failure();
/// +        let told = false;
/// ```
/// ```diff
/// src/vsync.rs
///          if changed {
///              self.collect_pace(&mut told);
/// +            told.iter().for_each(|pace| pace.notify_listeners());
/// ```
/// ```diff
/// src/vsync.rs
/// -            retirement.run(|| pace.notify_listeners());
/// +            if !retirement.has_failure() {
/// +                retirement.run(|| pace.notify_listeners());
/// +            }
/// ```
fn a_change_of_pace_is_told_below() {
    let driver = VsyncDriver::new();
    let middle = Vsync::new();
    let inner = Vsync::new();
    let _inner_seat = middle.attach_child(&inner).unwrap();
    let told = Rc::new(RefCell::new(Vec::new()));
    let subscription = inner.listen_pace({
        let (inner, told) = (inner.clone(), Rc::clone(&told));
        Rc::new(move || told.borrow_mut().push(inner.runs_in_real_time()))
    });
    let took = || std::mem::take(&mut *told.borrow_mut());

    let mut clock = MotionClock::new();
    let mut frame = || driver.tick_all(&clock.frame(Duration::ZERO));
    assert!(!driver.set_real_time(true), "nobody waits for it");
    frame();
    assert!(took().is_empty(), "not below the driver yet");
    let _middle_seat = driver.vsync().attach_child(&middle).unwrap();
    assert_eq!(took(), [true], "attached under a clock that runs");
    for (real, says) in [(true, vec![]), (false, vec![false]), (true, vec![true])] {
        assert_eq!(driver.set_real_time(real), !says.is_empty());
        assert!(took().is_empty(), "not before the frame");
        frame();
        assert_eq!(took(), says, "a clock at its own rate: {real}");
    }
    for (muted, says) in [(false, vec![]), (true, vec![false]), (false, vec![true])] {
        middle.set_muted(muted);
        assert_eq!(took(), says, "muted above: {muted}");
    }

    // The registry above is told first and fails.
    let failing = middle.listen_pace(Rc::new(|| panic!("a listener fails")));
    assert!(driver.set_real_time(false));
    let failure = std::panic::catch_unwind(std::panic::AssertUnwindSafe(&mut frame));
    assert!(failure.is_err(), "the failure reaches the frame");
    assert_eq!(took(), [false], "and the one below was told");
    drop(failing);

    drop(subscription);
    assert!(!driver.set_real_time(true));
    frame();
    assert!(took().is_empty(), "a listener that left is not told");
}

#[test]
fn vsync_admission_contract() {
    crate::run_table(&[
        (
            "muted ancestor gates enabled descendants",
            a_muted_ancestor_starves_an_unmuted_descendant,
        ),
        (
            "cycles refuse without corrupting the graph",
            a_cyclic_nesting_is_refused,
        ),
        (
            "completion listener retires its own registry seat",
            a_listener_may_unregister_from_inside_tick_all,
        ),
        (
            "a change of pace reaches who listens below",
            a_change_of_pace_is_told_below,
        ),
    ]);
}
