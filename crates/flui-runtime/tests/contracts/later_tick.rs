//! A run that the window shows by itself asks for its frame at a time of its own (ADR-0641): the host
//! sleeps until then, and a window is asked for a frame once it has come.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use flui_animation::{
    Animation, AnimationController, AnimationRunFuture, DrivenController, TickDemand,
};
use flui_foundation::{ManualClock, MonotonicClock};
use flui_runtime::settledness::UnsettledCauses;
use flui_runtime::testing::ScriptedSink;
use flui_runtime::ui_runtime::{DEFAULT_REFRESH_PERIOD, TurnDue, UiRuntime};
use flui_widgets::SizedBox;

const WAITS: Duration = Duration::from_millis(100);

/// Wants the next tick at this time since the epoch of the clock.
struct Later(Cell<Duration>);

impl TickDemand for Later {
    fn next_tick_at(&self) -> Option<Duration> {
        Some(self.0.get())
    }
}

/// A runtime with one animation under way, which waits for [`WAITS`].
struct Running {
    host: ManualClock,
    runtime: UiRuntime,
    sink: ScriptedSink,
    run: AnimationController,
    demand: Rc<Later>,
    /// How many times the host was woken for a frame.
    wakes: Arc<AtomicUsize>,
    _owner: DrivenController,
    _under_way: AnimationRunFuture,
}

impl Running {
    fn new() -> Self {
        let host = ManualClock::new();
        let wakes = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&wakes);
        let mut runtime = crate::owner_publication::runtime_with_wake_on(
            Arc::new(move || {
                counted.fetch_add(1, Ordering::Relaxed);
            }),
            flui_scheduler::ClockSource::Manual(host.clone()),
        );
        let mut sink = ScriptedSink::always_presents().with_size(400, 80);
        (runtime.attach_root_widget(&SizedBox::new(10.0, 10.0))).expect("the root attaches");
        let _ = runtime.pump(&mut host.clone(), &mut sink);

        let owner = AnimationController::builder(Duration::from_secs(1))
            .build_on(Some(&runtime.animation_registry()));
        let run = owner.controller().clone();
        let demand = Rc::new(Later(Cell::new(Duration::ZERO)));
        run.set_tick_demand(Some(Rc::clone(&demand) as _));
        let running = run.forward().expect("a run");
        let mut app = Self {
            host,
            runtime,
            sink,
            run,
            demand,
            wakes,
            _owner: owner,
            _under_way: running,
        };
        app.wait();
        app
    }

    /// A frame, after which the animation waits for [`WAITS`].
    fn wait(&mut self) {
        let now = self.host.now().saturating_duration_since(self.host.epoch());
        self.demand.0.set(now + WAITS);
        self.pump();
    }

    /// A frame; whether the host was woken for another.
    fn pump_wakes(&mut self) -> bool {
        let before = self.wakes.load(Ordering::Relaxed);
        self.pump();
        self.wakes.load(Ordering::Relaxed) > before
    }

    fn pump(&mut self) {
        let _ = (self.runtime).pump(&mut self.host.clone(), &mut self.sink);
    }
}

/// Red-check: leave the time out of the deadlines a host sleeps until.
/// ```diff
/// src/ui_runtime/frame_clock.rs
/// -                presentation.tick_served_at(),
/// +                None,
/// ```
/// Red-check: forget the time once it has come.
/// ```diff
/// src/presentation/motion.rs
/// -        (!waits && self.animation_registry_driver.animation_registry().has_running()).then_some(until)
/// +        (!waits && self.clock.now() < until).then_some(until)
/// ```
#[test]
fn a_host_sleeps_until_the_time_a_run_wants_its_tick_at() {
    let mut app = Running::new();
    let mut causes = UnsettledCauses::new(app.host.now());
    let due = app.host.now() + WAITS;
    assert_eq!(app.runtime.frame_due(), Some(due));
    assert_eq!(app.runtime.turn_due(&mut causes), TurnDue::Nothing);
    assert!(!causes.is_empty(), "the run is not over");
    assert!(!app.runtime.has_pending_work());
    assert!(!app.pump_wakes(), "the sleep goes on");

    app.host
        .advance(WAITS.saturating_sub(DEFAULT_REFRESH_PERIOD));
    assert_eq!(app.runtime.turn_due(&mut causes), TurnDue::Nothing);
    app.host.advance(DEFAULT_REFRESH_PERIOD);
    assert_eq!(
        app.runtime.frame_due(),
        Some(due),
        "its window is to be asked"
    );
    assert!(app.runtime.has_pending_due_work());
    assert_eq!(app.runtime.turn_due(&mut causes), TurnDue::Frame);

    app.wait();
    assert!((app.run.value() - 0.1).abs() < 1e-6, "{}", app.run.value());
    assert_eq!(app.runtime.turn_due(&mut causes), TurnDue::Nothing);
    assert_eq!(app.runtime.frame_due(), Some(app.host.now() + WAITS));
}

/// Who stops telling when in a sleep has the frame it was waited for: the host still wakes for it.
///
/// Red-check: ask once more in the sleep.
/// ```diff
/// src/presentation/motion.rs
/// -        let until = self.sleeps_until.get()?;
/// +        self.settle_next_tick();
/// +        let until = self.sleeps_until.get()?;
/// ```
#[test]
fn a_run_that_wants_each_frame_from_a_sleep_on_has_the_one_it_waits_for() {
    let mut app = Running::new();
    app.run.set_tick_demand(None);
    let due = app.host.now() + WAITS;
    assert_eq!(app.runtime.frame_due(), Some(due));
    app.host.advance(WAITS);
    assert!(app.pump_wakes(), "and each one after it");
    assert_eq!(app.runtime.frame_due(), None);
}

/// A time that is over asks for the next frame as any animation does, which the pace of the window
/// holds back, rather than for one at once.
///
/// Red-check: take it for a deadline.
/// ```diff
/// src/presentation/motion.rs
/// -            .set(at.filter(|at| *at > self.clock.now()));
/// +            .set(at);
/// ```
#[test]
fn a_time_that_is_over_is_no_work_that_is_due() {
    let mut app = Running::new();
    app.demand.0.set(Duration::ZERO);
    app.host.advance(WAITS);
    assert!(app.pump_wakes() && !app.runtime.has_pending_due_work());
    assert_eq!(app.runtime.frame_due(), None);
}
