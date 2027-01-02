//! Registry nesting, muting and owner retirement through public handles.

use flui_animation::__runtime::AnimationRegistryDriver;
use flui_animation::{
    Animation, AnimationController, AnimationRegistrationError, AnimationRegistry, AnimationStatus,
    MotionClock,
};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

#[test]
fn a_muted_ancestor_starves_an_unmuted_descendant() {
    let driver = AnimationRegistryDriver::new();
    let outer = driver.registry();
    let middle = AnimationRegistry::new();
    let inner = AnimationRegistry::new();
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

#[test]
fn a_cyclic_nesting_is_refused() {
    let driver = AnimationRegistryDriver::new();
    let outer = driver.registry();
    let inner = AnimationRegistry::new();
    outer.attach_child(&inner).unwrap();
    assert_eq!(
        inner.attach_child(outer),
        Err(AnimationRegistrationError::WouldCycle)
    );
    assert_eq!(
        outer.attach_child(outer),
        Err(AnimationRegistrationError::WouldCycle)
    );
    driver.tick_all(&MotionClock::new().frame(Duration::ZERO));
}

#[test]
fn a_listener_may_unregister_from_inside_tick_all() {
    let driver = AnimationRegistryDriver::new();
    let animation_registry = driver.registry();
    let owner =
        AnimationController::builder(Duration::from_millis(100)).build_on(Some(animation_registry));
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
    assert!(
        animation_registry.is_empty(),
        "retirement withdrew the registry seat"
    );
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
/// src/animation_registry.rs
/// -        self.tell_pace_due(retirement);
/// ```
/// ```diff
/// src/animation_registry.rs
/// -        self.tell_pace(&mut retirement.scope());
/// ```
/// ```diff
/// src/animation_registry.rs
/// -        let told = !retirement.has_failure();
/// +        let told = false;
/// ```
/// ```diff
/// src/animation_registry.rs
/// -        changed && self.has_pace_listeners()
/// +        if changed {
/// +            let mut told = Vec::new();
/// +            self.collect_pace(&mut told);
/// +            told.iter().for_each(|pace| pace.notify_listeners());
/// +            !told.is_empty()
/// +        } else {
/// +            false
/// +        }
/// ```
/// ```diff
/// src/animation_registry.rs
/// -            retirement.run(|| pace.notify_listeners());
/// +            if !retirement.has_failure() {
/// +                retirement.run(|| pace.notify_listeners());
/// +            }
/// ```
#[test]
fn a_change_of_pace_is_told_below() {
    let driver = AnimationRegistryDriver::new();
    let middle = AnimationRegistry::new();
    let inner = AnimationRegistry::new();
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
    let _middle_seat = driver.registry().attach_child(&middle).unwrap();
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
    let failure = flui_foundation::panic::catch(&mut frame);
    assert!(failure.is_err(), "the failure reaches the frame");
    assert_eq!(took(), [false], "and the one below was told");
    drop(failing);

    drop(subscription);
    assert!(!driver.set_real_time(true));
    frame();
    assert!(took().is_empty(), "a listener that left is not told");
}

#[test]
fn unmuting_nested_registry_sees_ancestor_policy_transition_and_requests_frame() {
    use std::cell::Cell;

    let frame_requests = Rc::new(Cell::new(0usize));
    let driver = AnimationRegistryDriver::new();
    driver.set_frame_requester(Some({
        let frame_requests = Rc::clone(&frame_requests);
        Rc::new(move || frame_requests.set(frame_requests.get() + 1))
    }));
    let middle = AnimationRegistry::new();
    let inner = AnimationRegistry::new();
    let _middle_seat = driver.registry().attach_child(&middle).unwrap();
    let _inner_seat = middle.attach_child(&inner).unwrap();

    let owner = AnimationController::builder(Duration::from_millis(200)).build_on(Some(&inner));
    let controller = owner.controller();
    controller
        .repeat(flui_animation::RepeatMode::Restart)
        .unwrap();

    let mut clock = MotionClock::new();
    clock.set_system_motion(flui_platform::MotionPreference::Reduce);
    driver.tick_all(&clock.frame(Duration::from_millis(16)));
    assert!(
        !driver.registry().has_running(),
        "repeat parks under MotionPolicy::Reduce"
    );

    // Mute both `middle` and `inner` before the `Full` tick so `middle` skips
    // descending into `inner`, leaving `inner`'s own `last_tick` at `Reduce`
    // while `driver` and `middle` record `Full`.
    middle.set_muted(true);
    inner.set_muted(true);
    clock.set_system_motion(flui_platform::MotionPreference::NoPreference);
    driver.tick_all(&clock.frame(Duration::from_millis(32)));

    frame_requests.set(0);
    middle.set_muted(false);
    assert_eq!(
        frame_requests.get(),
        0,
        "unmuting middle while inner is still muted must not request a frame"
    );

    inner.set_muted(false);
    assert!(
        frame_requests.get() > 0,
        "unmuting nested registry must inherit ancestor Full policy and request a frame for parked repeat"
    );
}

#[test]
fn attaching_child_to_nested_registry_inherits_ancestor_policy_and_requests_frame() {
    use std::cell::Cell;

    let frame_requests = Rc::new(Cell::new(0usize));
    let driver = AnimationRegistryDriver::new();
    driver.set_frame_requester(Some({
        let frame_requests = Rc::clone(&frame_requests);
        Rc::new(move || frame_requests.set(frame_requests.get() + 1))
    }));
    let middle = AnimationRegistry::new();
    let inner = AnimationRegistry::new();
    let _middle_seat = driver.registry().attach_child(&middle).unwrap();
    let _inner_seat = middle.attach_child(&inner).unwrap();

    // Seed all three registries with `Reduce`.
    let mut clock = MotionClock::new();
    clock.set_system_motion(flui_platform::MotionPreference::Reduce);
    driver.tick_all(&clock.frame(Duration::from_millis(16)));

    // Park a repeating controller on a separate `leaf` registry under `Reduce`.
    let leaf_driver = AnimationRegistryDriver::new();
    let leaf = AnimationRegistry::new();
    let leaf_seat = leaf_driver.registry().attach_child(&leaf).unwrap();
    let owner = AnimationController::builder(Duration::from_millis(200)).build_on(Some(&leaf));
    owner
        .controller()
        .repeat(flui_animation::RepeatMode::Restart)
        .unwrap();
    leaf_driver.tick_all(&clock.frame(Duration::from_millis(24)));
    assert!(
        !leaf_driver.registry().has_running(),
        "leaf repeat parks under Reduce"
    );
    leaf_driver.registry().detach_child(&leaf_seat);

    // Mute `middle` and tick `driver` with `Full`: `driver` and `middle` record
    // `Full`, while `inner.last_tick` stays at `Reduce`.
    middle.set_muted(true);
    clock.set_system_motion(flui_platform::MotionPreference::NoPreference);
    driver.tick_all(&clock.frame(Duration::from_millis(32)));
    middle.set_muted(false);

    frame_requests.set(0);
    let _attached = inner.attach_child(&leaf).unwrap();
    assert!(
        frame_requests.get() > 0,
        "attaching leaf with parked repeat to nested registry must inherit ancestor Full policy"
    );
}
