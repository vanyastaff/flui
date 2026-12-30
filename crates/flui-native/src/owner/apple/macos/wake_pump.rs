//! Wake-deadline actuation for the AppKit backend (ADR-0353 decision 2).
//!
//! # Why this module exists
//!
//! The application's handler answers the earliest wall-clock instant the
//! event loop should come back at. The Linux loops hand that to their poll
//! timeout and the Android backend checks it once per
//! iteration of its own loop. AppKit has neither: `[NSApplication run]` is an
//! opaque, unbounded run loop, so a deadline nothing actuated was dropped
//! on the floor and the process parked in
//! `_nextEventMatchingEventMask:untilDate:` with the handler never asked.
//! This module is that deadline's landing place.
//!
//! # The two things that make the shape what it is
//!
//! 1. **The hook re-enters `flui-app` and `APP_RUNTIME` is thread-local**, so
//!    it may only be consulted on the owner (main) thread — which rules out a
//!    background deadline thread and picks the main queue as the actuator.
//!    `exec_after_on_owner` schedules onto that queue without
//!    an Objective-C target class, so `[NSApp run]` keeps draining it
//!    unchanged.
//! 2. **A redraw request is not an idle point.** `request_redraw` runs inside
//!    the owner's dispatch, while `flui-app` has a UI runtime checked out, and
//!    the hook's contract is one consult per idle iteration. So
//!    [`WakePump::arm`] never consults: it schedules a look for the next
//!    owner-queue turn.
//!
//! A look is scheduled at a redraw request, after each run of a window's
//! delivery ([`WakePump::window_delivery`], as UIKit's loop looks after each
//! of its windows' runs), and after an owner turn of the loop that leaves a
//! deadline (`LoopControl`, [`WakePump::after_owner_turn`]). A window's run is
//! what follows a delivery up: the frame AppKit runs for a request, whenever
//! its display pass comes, may leave the deadline due again or arm a new one;
//! a state change reaches the application in the window's callback and can
//! leave a deadline no redraw request starts the pump for; input can arm a
//! gesture deadline with no frame asked. No owner turn of the loop need
//! follow any of them. The frame a covered window owes its surface is no part
//! of this deadline: its window serves it as a timed request of its own
//! (`PlatformWindow::request_frame_at`, ADR-0389), since a delivery here asks
//! every window and arms again after a frame of any.
//!
//! Each look arms and takes the deadline by the rule every native host shares
//! (`WakeDeadline::turn`): a due instant is delivered once, as a frame request
//! to every window, and armed again only after a frame ran, which the windows
//! count into the pump's count. The chain is self-limiting, which is what
//! keeps it from being a busy poll: a look that finds nothing armed, or
//! delivers what it found, schedules nothing more, so a deadline whose frames
//! the handler declines costs one delivery, and an idle app sends no redraw
//! requests and runs no frames, so nothing is ever scheduled for it.

use std::{
    cell::RefCell,
    rc::Rc,
    sync::{
        Arc, OnceLock, Weak,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use flui_platform::WindowHandler;
use flui_platform::input::capabilities::InputCapabilities;

use super::owner_lane::exec_after_on_owner;

use crate::owner::app_delivery::AppDelivery;
use crate::owner::apple::NativeOwner;
use crate::owner::apple::pump_delivery::{self, FollowedDelivery};
use crate::owner::wake_deadline::{FrameCount, WakeDeadline, WakeTurn};

/// Cross-thread tick scheduling state of a [`WakePump`].
///
/// Any thread may arm it (`MacOSRedraw::request_redraw`); once bound to the
/// AppKit main thread ([`WakePump::bind_main`]), scheduled ticks fire the
/// owner-local [`WakePump`] on the main queue.
pub(crate) struct PumpTicks {
    /// Supersedes stale ticks. An `arm` or a firing takes the next
    /// generation, and a tick whose generation is no longer current returns
    /// without acting.
    generation: AtomicU64,

    /// The instant the scheduled tick will run at, as microseconds since
    /// [`base`], or `0` when none is scheduled. Read by [`Self::arm`] to
    /// refuse to move a tick LATER — the rule that keeps a redraw burst from
    /// starving the pump (see `arm`).
    pending_at: AtomicU64,

    /// Bound by [`WakePump::bind_main`] on the AppKit main thread. Left unset
    /// in unit tests, which run on worker threads and fire ticks directly.
    on_main: OnceLock<NativeOwner<std::rc::Weak<WakePump>>>,
}

impl PumpTicks {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            generation: AtomicU64::new(0),
            pending_at: AtomicU64::new(0),
            on_main: OnceLock::new(),
        })
    }

    /// Ask the pump to make the loop come back.
    pub(crate) fn arm(self: &Arc<Self>) {
        if self.look_soon() {
            tracing::trace!(
                target: "flui.pace",
                event = "wake_pump_armed",
                "AppKit wake pump armed"
            );
        }
    }

    /// Schedule a look for the next owner-queue turn, unless a tick is
    /// queued no later than now; `true` when one was scheduled. Runs no user
    /// code, a `tracing` event included, so a window's run may call it while
    /// a panic unwinds.
    fn look_soon(self: &Arc<Self>) -> bool {
        let target = web_time::Instant::now();
        let pending = self.pending_at.load(Ordering::Acquire);
        if pending != 0 && base() + Duration::from_micros(pending) <= target {
            return false;
        }
        self.schedule(target);
        true
    }

    /// Schedule one tick for `target`, superseding any tick before it.
    fn schedule(self: &Arc<Self>, target: web_time::Instant) {
        self.pending_at
            .store(micros_since_base(target), Ordering::Release);
        let generation = self.generation.fetch_add(1, Ordering::AcqRel) + 1;
        if self.on_main.get().is_none() {
            return;
        }
        let delay = target.saturating_duration_since(web_time::Instant::now());
        let ticks = Arc::clone(self);
        exec_after_on_owner(delay, move || {
            if let Some(main) = objc2::MainThreadMarker::new()
                && let Some(pump) = ticks
                    .on_main
                    .get()
                    .and_then(|slot| slot.get(main).upgrade())
            {
                pump.fire(generation);
            }
        });
    }
}

/// The AppKit landing place for the platform's wake deadline.
///
/// Held as `Rc` by [`super::MacOSLoop`]; each AppKit window's redraw requester
/// holds a [`WeakWakePump`] to its [`PumpTicks`] and arms it from
/// `request_redraw`.
pub(crate) struct WakePump {
    /// The loop's delivery, whose handler [`Self::consult`] asks for its wake
    /// deadline, with no lock held.
    app: Rc<AppDelivery>,

    /// Asks this platform's windows for a frame. Set once at construction;
    /// never read under a borrow (see [`Self::fire`]).
    wake: Box<dyn Fn()>,

    /// Arms the loop's turn deadline ([`Self::follow_looks`]).
    after_look: std::cell::OnceCell<Box<dyn Fn()>>,

    /// Cross-thread tick scheduling state.
    ticks: Arc<PumpTicks>,

    /// The deadline armed and the last one delivered, on the owner thread.
    deadline: RefCell<WakeDeadline>,

    /// The frames this platform's windows' handlers ran, which tell a
    /// deadline a frame left due again from one nothing serviced.
    frames: FrameCount,
}

/// The epoch [`WakePump::pending_at`] counts from.
///
/// `web_time::Instant` has no representation as an integer and no
/// `from_micros`, so the deadline is stored as an offset from a process-wide
/// base fixed at first use. Nothing ever compares these offsets across
/// processes, so the base only has to be stable within one.
fn base() -> web_time::Instant {
    static BASE: std::sync::OnceLock<web_time::Instant> = std::sync::OnceLock::new();
    *BASE.get_or_init(web_time::Instant::now)
}

/// Microseconds from [`base`] to `instant`, for [`WakePump::pending_at`].
///
/// Never `0`, which `pending_at` reserves for "no tick queued": a tick
/// scheduled for the instant the base was fixed (the first `arm`) would
/// otherwise read as none and be superseded by the next arm.
fn micros_since_base(instant: web_time::Instant) -> u64 {
    u64::try_from(instant.saturating_duration_since(base()).as_micros())
        .unwrap_or(u64::MAX)
        .max(1)
}

impl WakePump {
    /// Build the pump. `wake` is invoked on the owner thread when a deadline
    /// has come due; it must be safe to call from there (see
    /// [`super::MacOSLoop`]'s construction site).
    pub(crate) fn new(app: Rc<AppDelivery>, wake: Box<dyn Fn()>) -> Rc<Self> {
        Rc::new(Self {
            app,
            wake,
            ticks: PumpTicks::new(),
            after_look: std::cell::OnceCell::new(),
            deadline: RefCell::new(WakeDeadline::default()),
            frames: FrameCount::default(),
        })
    }

    /// Call `after_look` at the end of each look. A look asked the windows for
    /// frames or found them asked, and AppKit gives a window it stopped drawing
    /// none, up to a second before it says so: the turn deadline, which names
    /// the instant their work is served without one (ADR-0507 §1), is asked
    /// for here as the loops that wait themselves ask it before each wait.
    pub(crate) fn follow_looks(&self, after_look: Box<dyn Fn()>) {
        let _ = self.after_look.set(after_look);
    }

    /// Bind the pump's scheduled GCD ticks to the AppKit main thread.
    pub(crate) fn bind_main(self: &Rc<Self>, main: objc2::MainThreadMarker) {
        let _ = self
            .ticks
            .on_main
            .set(NativeOwner::new(Rc::downgrade(self), main));
    }

    /// Cross-thread weak handle a window's redraw requester stores.
    pub(crate) fn downgrade_ticks(&self) -> WeakWakePump {
        Arc::downgrade(&self.ticks)
    }

    /// The delivery of a window opened with `handler`, whose input devices
    /// give it `capabilities`: each frame its handler runs raises the pump's
    /// count, and each run of its FIFO ends in a look
    /// ([`pump_delivery::window_delivery`]).
    pub(crate) fn window_delivery(
        &self,
        handler: Rc<dyn WindowHandler>,
        capabilities: InputCapabilities,
    ) -> FollowedDelivery {
        let ticks = Arc::downgrade(&self.ticks);
        pump_delivery::window_delivery(handler, capabilities, self.frames.clone(), move || {
            if let Some(ticks) = ticks.upgrade() {
                ticks.look_soon();
            }
        })
    }

    /// Ask the pump to make the loop come back. Called from `request_redraw`
    /// (and once as the run binds the application's handler), i.e. whenever a frame is
    /// about to happen.
    pub(crate) fn arm(&self) {
        self.ticks.arm();
    }

    /// An owner turn ended, an idle point: look at the wake deadline once and
    /// schedule a tick for it only when one is armed earlier than the tick
    /// queued, so a turn that leaves nothing due, or only an instant already
    /// delivered that no frame has run for since, costs no wake. A turn can
    /// leave a deadline no redraw request starts the pump for: a deadline a
    /// task sleeps until.
    pub(crate) fn after_owner_turn(&self) {
        let answer = self.consult();
        let frames = self.frames.get();
        // Armed here, taken by the tick at its instant, as the loops that
        // wait between the two do.
        let Some(deadline) = self.deadline.borrow_mut().arm(answer, frames) else {
            return;
        };
        let pending = self.ticks.pending_at.load(Ordering::Acquire);
        if pending != 0 && base() + Duration::from_micros(pending) <= deadline {
            return;
        }
        self.schedule(deadline);
    }

    /// Ask the application's handler for its wake deadline through the call
    /// point, with no lock held, because the handler walks every hosted UI
    /// runtime and takes gesture-arena locks.
    fn consult(&self) -> Option<web_time::Instant> {
        self.app.wake_deadline().or_resume(None)
    }

    /// Schedule one tick for `target`, superseding any tick before it.
    fn schedule(&self, target: web_time::Instant) {
        self.ticks.schedule(target);
    }

    /// A scheduled tick: deliver the deadline if it is due, otherwise wait
    /// for it.
    ///
    /// The tick leaves no tick queued unless it scheduled one (`TickEnd`),
    /// whether it returned or its hook or wake panicked; a newer tick
    /// scheduled meanwhile stays queued.
    fn fire(&self, generation: u64) {
        if self.ticks.generation.load(Ordering::Acquire) != generation {
            // A later arm superseded this tick; it owns the deadline now.
            return;
        }
        let _end = TickEnd {
            ticks: &self.ticks,
            generation,
            pending_at: self.ticks.pending_at.load(Ordering::Acquire),
        };
        self.run_tick();
    }

    /// What a current tick does.
    fn run_tick(&self) {
        let answer = self.consult();
        let now = web_time::Instant::now();
        let frames = self.frames.get();
        let turn = self.deadline.borrow_mut().turn(answer, now, frames);
        match turn {
            // Nothing armed, so there is nothing left to come back for: the
            // next look comes with a redraw request, a window's run or an
            // owner turn. Stopping HERE is what keeps an idle app from
            // ticking.
            WakeTurn::Idle => tracing::trace!(
                target: "flui.pace",
                event = "wake_pump_idle",
                "AppKit wake pump found no deadline armed; chain stopped"
            ),
            // The frames asked for run in display passes AppKit schedules,
            // and the run of each ends in a look (`window_delivery`): that
            // look sees whatever the frame left, so this tick schedules none.
            WakeTurn::Due(at) => {
                tracing::trace!(
                    target: "flui.pace",
                    event = "wake_pump_fired",
                    late_us = u64::try_from(now.saturating_duration_since(at).as_micros())
                        .unwrap_or(u64::MAX),
                    "AppKit wake pump firing a frame for a due deadline"
                );
                (self.wake)();
            }
            WakeTurn::Wait(at) => self.schedule(at),
        }
        if let Some(after_look) = self.after_look.get() {
            after_look();
        }
    }
}

/// Clears [`PumpTicks::pending_at`] as a tick ends, by return or by unwinding,
/// unless a newer tick was scheduled meanwhile (a new generation and
/// instant), which stays. This tick has run, so it is no longer queued:
/// leaving its expired instant behind would make every later `arm` read a
/// tick still queued earlier than its own target and schedule nothing, and
/// the next real deadline (no-present fallback, device recovery) would never
/// wake the loop.
struct TickEnd<'a> {
    ticks: &'a PumpTicks,
    generation: u64,
    pending_at: u64,
}

impl Drop for TickEnd<'_> {
    fn drop(&mut self) {
        if self.ticks.generation.load(Ordering::Acquire) == self.generation {
            let _ = self.ticks.pending_at.compare_exchange(
                self.pending_at,
                0,
                Ordering::AcqRel,
                Ordering::Acquire,
            );
        }
    }
}

/// Weak handle a window's redraw requester stores (see `MacOSWindow::install_wake_pump`).
pub(crate) type WeakWakePump = Weak<PumpTicks>;

#[cfg(test)]
mod tests {
    use super::*;

    use crate::owner::app_delivery::testing::{AppLog, Bound, bind};
    use std::rc::Rc;

    /// A pump whose loop's delivery is bound to a recording handler, which
    /// answers no deadline until a test says otherwise.
    fn silent_pump() -> (Rc<WakePump>, Rc<AppLog>, Bound) {
        let app = Rc::new(AppDelivery::new());
        let pump = WakePump::new(
            Rc::clone(&app),
            Box::new(|| panic!("this pump must not request a frame")),
        );
        let handler = AppLog::new();
        let run = bind(app, handler.clone());
        (pump, handler, run)
    }

    #[test]
    fn an_arm_never_moves_a_pending_tick_later() {
        // The anti-starvation rule. Without it a redraw burst cancels its own
        // ticks: every request takes a generation, so the tick the previous
        // one scheduled never runs — measured as 241 arms, 0 firings, 238
        // superseded, with the deadline armed in the middle of the burst
        // never consulted at all.
        let (pump, _app, _run) = silent_pump();
        // A tick already due: an earlier request of the burst scheduled it
        // for its own turn. This arm's target is now, which is no earlier, so
        // the pending tick must be left alone.
        let due = micros_since_base(web_time::Instant::now());
        pump.ticks.pending_at.store(due, Ordering::Release);
        // `pending_at` is whole microseconds from the base and never 0, so
        // the tick stored can lie up to a microsecond ahead of now: an arm
        // inside that microsecond is earlier, and moves it. Let it come due.
        while base().elapsed() <= Duration::from_micros(due) {
            std::hint::spin_loop();
        }
        let before = pump.ticks.generation.load(Ordering::Acquire);
        pump.arm();
        assert_eq!(
            pump.ticks.generation.load(Ordering::Acquire),
            before,
            "an arm later than the pending tick must not re-schedule it"
        );
    }

    /// A redraw request runs inside the owner's dispatch, where `flui-app`
    /// has the asking runtime checked out and its hook answers `Busy`; the
    /// counter app aborted on start that way. The arm schedules the look
    /// instead of taking it. Red-check: consult in `arm` again.
    /// ```diff macos
    /// src/owner/apple/macos/wake_pump.rs
    /// -        self.ticks.arm();
    /// +        let _ = self.consult();
    /// +        self.ticks.arm();
    /// ```
    #[test]
    fn an_arm_schedules_the_look_instead_of_consulting() {
        use std::sync::atomic::AtomicUsize;

        let (pump, app, _run) = silent_pump();
        let consults = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&consults);
        app.answer_deadline_with(move || -> Option<web_time::Instant> {
            counted.fetch_add(1, Ordering::AcqRel);
            None
        });
        let before = pump.ticks.generation.load(Ordering::Acquire);

        pump.arm();

        assert_eq!(
            consults.load(Ordering::Acquire),
            0,
            "the arm consulted the hook inside the caller's dispatch"
        );
        assert_ne!(
            pump.ticks.generation.load(Ordering::Acquire),
            before,
            "the arm scheduled no look"
        );
        assert_ne!(
            pump.ticks.pending_at.load(Ordering::Acquire),
            0,
            "the scheduled look does not read as queued"
        );
    }

    /// A look that finds nothing armed stops the chain: the next look comes
    /// with a redraw request, a window's run or an owner turn. Red-check:
    /// leave the tick's instant queued.
    /// ```diff macos
    /// src/owner/apple/macos/wake_pump.rs
    ///  self.pending_at,
    /// -                0,
    /// +                self.pending_at,
    /// ```
    #[test]
    fn an_empty_look_stops_the_chain() {
        let (pump, app, _run) = silent_pump();
        app.answer_deadline_with(|| -> Option<web_time::Instant> { None });
        pump.arm();
        let generation = pump.ticks.generation.load(Ordering::Acquire);

        pump.fire(generation);

        assert_eq!(
            pump.ticks.pending_at.load(Ordering::Acquire),
            0,
            "an empty look kept the chain going"
        );
    }

    /// A due deadline is delivered once; a frame that runs in a window the
    /// pump's delivery built, however late, raises the pump's count and asks
    /// for the look that delivers the same instant again. Red-check: build
    /// the window's delivery with `WindowDelivery::new`.
    /// ```diff macos
    /// src/owner/apple/pump_delivery.rs
    /// -        WindowDelivery::counting_frames(handler, capabilities, frames).after_each_run(look),
    /// +        WindowDelivery::new(handler, capabilities),
    /// ```
    #[test]
    fn a_frame_of_a_pump_window_lets_the_deadline_be_delivered_again() {
        use std::sync::atomic::AtomicUsize;

        use flui_platform::{EventTime, FrameRequest};
        use flui_testing::window_handler::RecordingWindowHandler;

        let app = Rc::new(AppDelivery::new());
        let wakes = Arc::new(AtomicUsize::new(0));
        let woken = Arc::clone(&wakes);
        let pump = WakePump::new(
            Rc::clone(&app),
            Box::new(move || {
                woken.fetch_add(1, Ordering::Relaxed);
            }),
        );
        let log = AppLog::new();
        let _run = bind(app, log.clone());
        let due = web_time::Instant::now();
        log.answer_deadline_with(move || -> Option<web_time::Instant> { Some(due) });
        let window = RecordingWindowHandler::new();
        window.react_to_frame(|_| {});
        let delivery = pump
            .window_delivery(window, InputCapabilities::UNAVAILABLE)
            .into_inner();
        let fire = || pump.fire(pump.ticks.generation.load(Ordering::Acquire));

        fire();
        assert_eq!(wakes.load(Ordering::Relaxed), 1, "delivered at its instant");
        fire();
        assert_eq!(
            wakes.load(Ordering::Relaxed),
            1,
            "and once while no frame ran"
        );

        delivery.dispatch_frame(FrameRequest::new(EventTime::from_nanos(1)));
        assert_ne!(
            pump.ticks.pending_at.load(Ordering::Acquire),
            0,
            "the frame's run asked for no look"
        );
        fire();
        assert_eq!(
            wakes.load(Ordering::Relaxed),
            2,
            "the frame that ran lets the instant be delivered again"
        );
    }

    /// A tick whose hook panics is contained by the GCD boundary, and must not
    /// leave the expired tick looking queued: `arm` would then refuse every
    /// later deadline. Red-check: drop the `TickEnd` guard.
    /// ```diff macos
    /// src/owner/apple/macos/wake_pump.rs
    /// -        let _end = TickEnd {
    /// -            ticks: &self.ticks,
    /// -            generation,
    /// -            pending_at: self.ticks.pending_at.load(Ordering::Acquire),
    /// -        };
    /// ```
    #[test]
    fn a_tick_whose_hook_panics_leaves_no_tick_queued() {
        let (pump, app, _run) = silent_pump();
        app.answer_deadline_with(|| -> Option<web_time::Instant> { panic!("a failing wake hook") });
        // The tick being fired: a nonzero instant, whatever the base.
        pump.ticks.pending_at.store(
            micros_since_base(web_time::Instant::now() + Duration::from_millis(5)),
            Ordering::Release,
        );
        let generation = pump.ticks.generation.load(Ordering::Acquire);

        let fired = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            pump.fire(generation);
        }));

        assert!(
            fired.is_err(),
            "the hook's panic reaches the tick's boundary"
        );
        assert_eq!(
            pump.ticks.pending_at.load(Ordering::Acquire),
            0,
            "the failed tick still reads as queued"
        );
    }

    /// A hook that scheduled a newer tick before it panicked keeps that tick:
    /// only the failed tick stops reading as queued. Red-check: clear
    /// `pending_at` without comparing the generation and instant.
    /// ```diff macos
    /// src/owner/apple/macos/wake_pump.rs
    /// -        if self.ticks.generation.load(Ordering::Acquire) == self.generation {
    /// -            let _ = self.ticks.pending_at.compare_exchange(
    /// -                self.pending_at,
    /// -                0,
    /// -                Ordering::AcqRel,
    /// -                Ordering::Acquire,
    /// -            );
    /// -        }
    /// +        self.ticks.pending_at.store(0, Ordering::Release);
    /// ```
    #[test]
    fn a_tick_whose_hook_rearms_then_panics_keeps_the_newer_tick() {
        use std::sync::atomic::AtomicBool;

        let (pump, app, _run) = silent_pump();
        let weak = Rc::downgrade(&pump);
        let rearmed = AtomicBool::new(false);
        app.answer_deadline_with(move || -> Option<web_time::Instant> {
            if !rearmed.swap(true, Ordering::AcqRel)
                && let Some(pump) = weak.upgrade()
            {
                pump.schedule(web_time::Instant::now() + Duration::from_millis(50));
            }
            panic!("a wake hook that re-armed, then failed")
        });
        pump.ticks.pending_at.store(
            micros_since_base(web_time::Instant::now() + Duration::from_millis(5)),
            Ordering::Release,
        );
        let generation = pump.ticks.generation.load(Ordering::Acquire);

        let fired = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            pump.fire(generation);
        }));

        assert!(
            fired.is_err(),
            "the hook's panic reaches the tick's boundary"
        );
        assert_ne!(
            pump.ticks.pending_at.load(Ordering::Acquire),
            0,
            "the newer tick the hook scheduled no longer reads as queued"
        );
    }
}
