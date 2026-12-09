//! Run ownership reaches value listeners: on a live source, a value listener
//! that reads `is_animating()` at each notification reads, after any command
//! that starts or ends a run, what `is_animating()` answers. A disposal ends
//! the answer and calls no listener (ADR-0425 §2).

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use flui_animation::{
    Animation, AnimationController, AnimationSwitch, DrivenController, RepeatMode, RepeatSpec,
    Simulation, Vsync,
};
use flui_foundation::Subscription;

fn controller() -> (DrivenController, AnimationController) {
    let owner =
        AnimationController::builder(Duration::from_millis(100)).build_on(Some(&Vsync::new()));
    let handle = owner.controller().clone();
    (owner, handle)
}

/// What a value listener of `source` last read of its run ownership, and how
/// many times it was called. Starts from the answer at subscription.
struct Heard {
    animating: Rc<Cell<bool>>,
    calls: Rc<Cell<usize>>,
    _subscription: Subscription,
}

impl Heard {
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

    fn agrees_with(&self, source: &impl Animation<f64>, operation: &str) {
        assert_eq!(
            self.animating.get(),
            source.is_animating(),
            "after {operation}, a value listener heard is_animating() = {} while it answers {}",
            self.animating.get(),
            source.is_animating(),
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
fn no_change_of_run_ownership_is_silent() {
    crate::run_table(&[
        ("forward starts a run", forward_starts_a_run),
        ("reverse starts a run", reverse_starts_a_run),
        ("animate_to starts a run", animate_to_starts_a_run),
        ("animate_back starts a run", animate_back_starts_a_run),
        ("repeat starts a run", repeat_starts_a_run),
        ("fling starts a run", fling_starts_a_run),
        (
            "animate_with starts a run that holds its value",
            animate_with_starts_a_run_that_holds_its_value,
        ),
        ("stop ends a run", stop_ends_a_run),
        (
            "set_value at the current value ends a run",
            set_value_at_the_current_value_ends_a_run,
        ),
        ("reset ends a run", reset_ends_a_run),
        ("the last tick ends a run", the_last_tick_ends_a_run),
        (
            "a switch over a stopped controller is heard at rest",
            a_switch_over_a_stopped_controller_is_heard_at_rest,
        ),
        (
            "a disposal mid-run calls no listener",
            a_disposal_mid_run_calls_no_listener,
        ),
    ]);
}

fn forward_starts_a_run() {
    let (_owner, c) = controller();
    let heard = Heard::on(&c);
    c.forward().unwrap();
    heard.agrees_with(&c, "forward");
    assert!(c.is_animating());
}

fn reverse_starts_a_run() {
    let (_owner, c) = controller();
    c.set_value(1.0).unwrap();
    let heard = Heard::on(&c);
    c.reverse().unwrap();
    heard.agrees_with(&c, "reverse");
    assert!(c.is_animating());
}

fn animate_to_starts_a_run() {
    let (_owner, c) = controller();
    let heard = Heard::on(&c);
    c.animate_to(0.5, None).unwrap();
    heard.agrees_with(&c, "animate_to");
    assert!(c.is_animating());
}

fn animate_back_starts_a_run() {
    let (_owner, c) = controller();
    c.set_value(1.0).unwrap();
    let heard = Heard::on(&c);
    c.animate_back(0.5, None).unwrap();
    heard.agrees_with(&c, "animate_back");
    assert!(c.is_animating());
}

fn repeat_starts_a_run() {
    let (_owner, c) = controller();
    let heard = Heard::on(&c);
    c.repeat(RepeatSpec::new(RepeatMode::Restart)).unwrap();
    heard.agrees_with(&c, "repeat");
    assert!(c.is_animating());
}

fn fling_starts_a_run() {
    let (_owner, c) = controller();
    let heard = Heard::on(&c);
    c.fling(1.0).unwrap();
    heard.agrees_with(&c, "fling");
    assert!(c.is_animating());
}

fn animate_with_starts_a_run_that_holds_its_value() {
    let (_owner, c) = controller();
    let heard = Heard::on(&c);
    c.animate_with(Settled(0.0)).unwrap();
    heard.agrees_with(&c, "animate_with");
    c.tick_at(Duration::from_millis(16));
    heard.agrees_with(&c, "a tick that keeps the value");
    assert!(c.is_animating());
}

fn stop_ends_a_run() {
    let (_owner, c) = controller();
    c.forward().unwrap();
    c.tick_at(Duration::from_millis(16));
    let heard = Heard::on(&c);
    c.stop().unwrap();
    heard.agrees_with(&c, "stop");
    assert!(!c.is_animating());
}

fn set_value_at_the_current_value_ends_a_run() {
    let (_owner, c) = controller();
    c.forward().unwrap();
    let heard = Heard::on(&c);
    c.set_value(c.value()).unwrap();
    heard.agrees_with(&c, "set_value");
    assert!(!c.is_animating());
}

fn reset_ends_a_run() {
    let (_owner, c) = controller();
    c.forward().unwrap();
    let heard = Heard::on(&c);
    c.reset().unwrap();
    heard.agrees_with(&c, "reset");
    assert!(!c.is_animating());
}

fn the_last_tick_ends_a_run() {
    let (_owner, c) = controller();
    c.forward().unwrap();
    let heard = Heard::on(&c);
    c.tick_at(Duration::from_millis(16));
    heard.agrees_with(&c, "a tick inside the run");
    c.tick_at(Duration::from_millis(200));
    heard.agrees_with(&c, "the last tick");
    assert!(!c.is_animating());
}

fn a_switch_over_a_stopped_controller_is_heard_at_rest() {
    let (_owner, c) = controller();
    c.forward().unwrap();
    let switch = AnimationSwitch::new(Rc::new(c.clone()), None);
    let heard = Heard::on(&switch);
    c.stop().unwrap();
    heard.agrees_with(&switch, "stop of the switch's current controller");
    assert!(!switch.is_animating());
}

fn a_disposal_mid_run_calls_no_listener() {
    let (mut owner, c) = controller();
    c.forward().unwrap();
    let heard = Heard::on(&c);
    owner.dispose();
    assert_eq!(heard.calls.get(), 0, "a disposal called a value listener");
    assert!(!c.is_animating());
}
