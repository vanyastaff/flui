//! A run that the window shows by itself asks for its frame at a time of its own (ADR-0641): the host
//! sleeps until then, and a window is asked for a frame once it has come.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use flui_animation::{Animation, AnimationController, TickDemand};
use flui_foundation::{ManualClock, MonotonicClock};
use flui_runtime::settledness::UnsettledCauses;
use flui_runtime::testing::ScriptedSink;
use flui_runtime::ui_runtime::{DEFAULT_REFRESH_PERIOD, TurnDue};
use flui_widgets::SizedBox;

const WAITS: Duration = Duration::from_millis(100);

/// Wants the next tick at this time since the epoch of the clock.
struct Later(Cell<Duration>);

impl TickDemand for Later {
    fn next_tick_at(&self) -> Option<Duration> {
        Some(self.0.get())
    }
}

/// Red-check: leave the time out of the deadlines a host sleeps until.
/// ```diff
/// src/ui_runtime/frame_clock.rs
/// -                presentation.tick_served_at(),
/// +                None,
/// ```
/// Red-check: serve it as no work that is due.
/// ```diff
/// src/presentation/motion.rs
/// -                NextTick::At(at) => (self.tick_instant(at)).is_none_or(|at| self.clock.now() >= at),
/// +                NextTick::At(at) => self.tick_instant(at).is_none(),
/// ```
#[test]
fn a_host_sleeps_until_the_time_a_run_wants_its_tick_at() {
    let host = ManualClock::new();
    let mut runtime = crate::owner_publication::runtime_with_wake_on(
        Arc::new(|| {}),
        flui_scheduler::ClockSource::Manual(host.clone()),
    );
    let mut sink = ScriptedSink::always_presents().with_size(400, 80);
    (runtime.attach_root_widget(&SizedBox::new(10.0, 10.0))).expect("the root attaches");
    let _ = runtime.pump(&mut host.clone(), &mut sink);

    let owner =
        AnimationController::builder(Duration::from_secs(1)).build_on(Some(&runtime.vsync()));
    let run = owner.controller();
    let since_epoch = || host.now().saturating_duration_since(host.epoch());
    let demand = Rc::new(Later(Cell::new(since_epoch() + WAITS)));
    run.set_tick_demand(Some(Rc::clone(&demand) as _));
    let _running = run.forward().expect("a run");
    let _ = runtime.pump(&mut host.clone(), &mut sink);

    let mut causes = UnsettledCauses::new(host.now());
    let due = host.now() + WAITS;
    assert_eq!(runtime.frame_due(), Some(due));
    assert_eq!(runtime.turn_due(&mut causes), TurnDue::Nothing);
    assert!(!causes.is_empty(), "the run is not over");
    assert!(!runtime.has_pending_work() && !runtime.needs_redraw());

    host.advance(WAITS - DEFAULT_REFRESH_PERIOD);
    assert_eq!(runtime.turn_due(&mut causes), TurnDue::Nothing);
    host.advance(DEFAULT_REFRESH_PERIOD);
    assert_eq!(runtime.frame_due(), Some(due), "its window is to be asked");
    assert!(runtime.has_pending_due_work());
    assert_eq!(runtime.turn_due(&mut causes), TurnDue::Frame);

    demand.0.set(since_epoch() + WAITS);
    let _ = runtime.pump(&mut host.clone(), &mut sink);
    assert!((run.value() - 0.1).abs() < 1e-6, "{}", run.value());
    assert_eq!(runtime.turn_due(&mut causes), TurnDue::Nothing);
    assert_eq!(runtime.frame_due(), Some(host.now() + WAITS));
}
