//! When a registry wants its next tick ([`AnimationRegistry::next_tick`]): with the next frame, or
//! later where each run has somebody who says so ([`TickDemand`]).

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use flui_animation::__runtime::AnimationRegistryDriver;
use flui_animation::{
    AnimationController, AnimationRegistry, MotionClock, NextTick, PlaybackRate, TickDemand,
};

const SECOND: Duration = Duration::from_secs(1);

/// Wants a tick at this time.
#[derive(Default)]
struct Later(Cell<Option<Duration>>);

impl TickDemand for Later {
    fn next_tick_at(&self) -> Option<Duration> {
        self.0.get()
    }
}

/// Red-check: leave nested registries out.
/// ```diff
/// src/animation_registry/next_tick.rs
/// -        (inner.children.iter()).all(|registered| registered.child.gather_demands(into))
/// +        true
/// ```
#[test]
fn the_sooner_of_two_runs_is_when_the_registry_wants_its_tick() {
    let driver = AnimationRegistryDriver::new();
    let nested = AnimationRegistry::new();
    driver.animation_registry().attach_child(&nested).unwrap();
    let wants = || driver.animation_registry().next_tick();
    let [one, other] = [driver.animation_registry(), &nested]
        .map(|registry| AnimationController::builder(SECOND).build_on(Some(registry)));
    let [late, soon] = [(); 2].map(|()| Rc::new(Later::default()));
    one.controller()
        .set_tick_demand(Some(Rc::clone(&late) as _));
    other
        .controller()
        .set_tick_demand(Some(Rc::clone(&soon) as _));
    assert_eq!(wants(), NextTick::Never, "nothing runs");

    let _one = one.controller().forward().unwrap();
    assert_eq!(wants(), NextTick::NextFrame, "nobody says when");
    late.0.set(Some(Duration::from_millis(300)));
    assert_eq!(wants(), NextTick::At(Duration::from_millis(300)));

    let _other = other.controller().forward().unwrap();
    assert_eq!(wants(), NextTick::NextFrame, "the other wants the next");
    soon.0.set(Some(Duration::from_millis(200)));
    assert_eq!(wants(), NextTick::At(Duration::from_millis(200)));
    nested.set_muted(true);
    assert_eq!(wants(), NextTick::At(Duration::from_millis(300)));

    one.controller().set_tick_demand(None);
    assert_eq!(wants(), NextTick::NextFrame);
}

/// Red-check: wait with the rate.
/// ```diff
/// src/controller/demand.rs
/// -            .filter(|_| inner.pending_rate.is_none()))
/// +            .filter(|_| true))
/// ```
#[test]
fn a_rate_to_come_is_taken_up_by_the_next_frame() {
    let driver = AnimationRegistryDriver::new();
    let owner = AnimationController::builder(SECOND).build_on(Some(driver.animation_registry()));
    let run = owner.controller();
    run.set_tick_demand(Some(Rc::new(Later(Cell::new(Some(SECOND))))));
    let _running = run.forward().unwrap();
    let mut clock = MotionClock::new();
    driver.tick_all(&clock.frame(Duration::ZERO));
    assert_eq!(
        driver.animation_registry().next_tick(),
        NextTick::At(SECOND)
    );
    run.set_playback_rate(PlaybackRate::try_new(2.0).unwrap());
    assert_eq!(driver.animation_registry().next_tick(), NextTick::NextFrame);
    driver.tick_all(&clock.frame(Duration::from_millis(16)));
    assert_eq!(
        driver.animation_registry().next_tick(),
        NextTick::At(SECOND)
    );
}
