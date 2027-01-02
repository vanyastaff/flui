//! Run ownership reaches value listeners: on a live source, a value listener
//! that reads `is_animating()` at each notification reads, after any command
//! that starts or ends a run, what `is_animating()` answers. A disposal ends
//! the answer and calls no listener (ADR-0425 §2).

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use flui_animation::{
    Animation, AnimationController, AnimationRegistry, AnimationSwitch, DrivenController,
    RepeatMode, RepeatSpec, Simulation,
};
use flui_foundation::{Listenable, Subscription};

fn controller() -> (DrivenController, AnimationController) {
    let owner = AnimationController::builder(Duration::from_millis(100))
        .build_on(Some(&AnimationRegistry::new()));
    let handle = owner.controller().clone();
    (owner, handle)
}

/// What a value listener of `source` last read of its run ownership, and how
/// many times it was called. Starts from the answer at subscription.
struct OwnershipListener {
    animating: Rc<Cell<bool>>,
    calls: Rc<Cell<usize>>,
    _subscription: Subscription,
}

impl OwnershipListener {
    fn on<A: Animation<f64> + Clone + 'static>(source: &A) -> Self {
        let animating = Rc::new(Cell::new(source.is_animating()));
        let calls = Rc::new(Cell::new(0));
        let reader = source.clone();
        let subscription = source.listen(Rc::new({
            let animating = Rc::clone(&animating);
            let calls = Rc::clone(&calls);
            move || {
                animating.set(reader.is_animating());
                calls.set(calls.get() + 1);
            }
        }));
        Self {
            animating,
            calls,
            _subscription: subscription,
        }
    }

    fn agrees_with(&self, source: &impl Animation<f64>, operation: &str, calls: usize) {
        assert_eq!(
            self.animating.get(),
            source.is_animating(),
            "after {operation}, a value listener heard is_animating() = {} while it answers {}",
            self.animating.get(),
            source.is_animating(),
        );
        assert_eq!(
            self.calls.get(),
            calls,
            "after {operation}, a value listener was notified {} times, not {calls}",
            self.calls.get()
        );
    }
}

struct Settled(f64);

impl Simulation for Settled {
    fn x(&self, _: f64) -> f64 {
        self.0
    }
    fn dx(&self, _: f64) -> f64 {
        0.0
    }
    fn is_done(&self, _: f64) -> bool {
        false
    }
}

#[test]
fn forward_starts_a_run() {
    let (_owner, c) = controller();
    let ownership_listener = OwnershipListener::on(&c);
    c.forward().unwrap();
    ownership_listener.agrees_with(&c, "forward", 1);
    assert!(c.is_animating());
}

#[test]
fn reverse_starts_a_run() {
    let (_owner, c) = controller();
    c.set_value(1.0).unwrap();
    let ownership_listener = OwnershipListener::on(&c);
    c.reverse().unwrap();
    ownership_listener.agrees_with(&c, "reverse", 1);
    assert!(c.is_animating());
}

#[test]
fn animate_to_starts_a_run() {
    let (_owner, c) = controller();
    let ownership_listener = OwnershipListener::on(&c);
    c.animate_to(0.5, None).unwrap();
    ownership_listener.agrees_with(&c, "animate_to", 1);
    assert!(c.is_animating());
}

#[test]
fn animate_back_starts_a_run() {
    let (_owner, c) = controller();
    c.set_value(1.0).unwrap();
    let ownership_listener = OwnershipListener::on(&c);
    c.animate_back(0.5, None).unwrap();
    ownership_listener.agrees_with(&c, "animate_back", 1);
    assert!(c.is_animating());
}

#[test]
fn repeat_starts_a_run() {
    let (_owner, c) = controller();
    let ownership_listener = OwnershipListener::on(&c);
    c.repeat(RepeatSpec::new(RepeatMode::Restart)).unwrap();
    ownership_listener.agrees_with(&c, "repeat", 1);
    assert!(c.is_animating());
}

#[test]
fn fling_starts_a_run() {
    let (_owner, c) = controller();
    let ownership_listener = OwnershipListener::on(&c);
    c.fling(1.0).unwrap();
    ownership_listener.agrees_with(&c, "fling", 1);
    assert!(c.is_animating());
}

#[test]
fn animate_with_starts_a_run_that_holds_its_value() {
    let (_owner, c) = controller();
    let ownership_listener = OwnershipListener::on(&c);
    c.animate_with(Settled(0.0)).unwrap();
    ownership_listener.agrees_with(&c, "animate_with", 1);
    c.tick_at(Duration::from_millis(16));
    ownership_listener.agrees_with(&c, "a tick that keeps the value", 2);
    assert!(c.is_animating());
}

#[test]
fn stop_ends_a_run() {
    let (_owner, c) = controller();
    c.forward().unwrap();
    c.tick_at(Duration::from_millis(16));
    let ownership_listener = OwnershipListener::on(&c);
    c.stop().unwrap();
    ownership_listener.agrees_with(&c, "stop", 1);
    assert!(!c.is_animating());
}

#[test]
fn set_value_at_the_current_value_ends_a_run() {
    let (_owner, c) = controller();
    c.forward().unwrap();
    let ownership_listener = OwnershipListener::on(&c);
    c.set_value(c.value()).unwrap();
    ownership_listener.agrees_with(&c, "set_value", 1);
    assert!(!c.is_animating());
}

#[test]
fn reset_ends_a_run() {
    let (_owner, c) = controller();
    c.forward().unwrap();
    let ownership_listener = OwnershipListener::on(&c);
    c.reset().unwrap();
    ownership_listener.agrees_with(&c, "reset", 1);
    assert!(!c.is_animating());
}

#[test]
fn the_last_tick_ends_a_run() {
    let (_owner, c) = controller();
    c.forward().unwrap();
    let ownership_listener = OwnershipListener::on(&c);
    c.tick_at(Duration::from_millis(16));
    ownership_listener.agrees_with(&c, "a tick inside the run", 1);
    c.tick_at(Duration::from_millis(200));
    ownership_listener.agrees_with(&c, "the last tick", 2);
    assert!(!c.is_animating());
}

#[test]
fn a_switch_over_a_stopped_controller_is_heard_at_rest() {
    let (_owner, c) = controller();
    c.forward().unwrap();
    let switch = AnimationSwitch::new(Rc::new(c.clone()), None);
    let ownership_listener = OwnershipListener::on(&switch);
    c.stop().unwrap();
    ownership_listener.agrees_with(&switch, "stop of the switch's current controller", 1);
    assert!(!switch.is_animating());
}

#[test]
fn a_disposal_mid_run_calls_no_listener() {
    let (mut owner, c) = controller();
    c.forward().unwrap();
    let ownership_listener = OwnershipListener::on(&c);
    owner.dispose();
    assert_eq!(
        ownership_listener.calls.get(),
        0,
        "a disposal called a value listener"
    );
    assert!(!c.is_animating());
}

#[test]
fn a_run_that_displaces_a_run_is_silent() {
    let (_owner, c) = controller();
    c.forward().unwrap();
    let ownership_listener = OwnershipListener::on(&c);
    c.animate_to(0.5, None).unwrap();
    assert!(c.is_animating());
    assert_eq!(
        ownership_listener.calls.get(),
        0,
        "a run that displaced a run notified"
    );
}

/// Without a clock a run settles at its call, inside the drain, and a status
/// listener that starts the next run leaves it to settle on a later turn: the
/// drain yields with that run installed, and its listeners hear it first.
#[test]
fn a_restart_from_a_status_listener_without_a_clock_is_heard() {
    let mut owner = AnimationController::builder(Duration::from_millis(100)).build_on(None);
    let c = owner.controller().clone();
    let restarted = Rc::new(Cell::new(false));
    let _status = c.listen_status(Rc::new({
        let c = c.clone();
        let restarted = Rc::clone(&restarted);
        move |status| {
            if status.is_forward_settled() && !restarted.replace(true) {
                let _ = c.reverse();
            }
        }
    }));
    let ownership_listener = OwnershipListener::on(&c);
    c.forward().unwrap();
    assert!(
        restarted.get(),
        "the status listener restarted the controller"
    );
    assert_eq!(
        ownership_listener.animating.get(),
        c.is_animating(),
        "after a restart from a status listener, a value listener heard is_animating() = {}",
        ownership_listener.animating.get()
    );
    owner.dispose();
}

#[test]
fn a_listener_that_panics_at_the_start_leaves_the_run() {
    let (_owner, c) = controller();
    let failing = c.listen(Rc::new(|| std::panic::panic_any("start listener failure")));
    let ownership_listener = OwnershipListener::on(&c);
    let failure = flui_foundation::panic::catch(|| c.forward().map(drop))
        .expect_err("the listener's failure resumes from the command");
    assert_eq!(
        failure.payload().downcast_ref::<&str>().copied(),
        Some("start listener failure")
    );
    assert!(c.is_animating(), "the run outlives its listener's failure");
    ownership_listener.agrees_with(&c, "forward under a failing listener", 1);
    drop(failing);
    c.stop().unwrap();
    ownership_listener.agrees_with(&c, "stop after the failure", 2);
}
