//! The return of a given-up GPU device (ADR-0602) through a window's own wakes: when the host
//! tries, what each answer of the driver leaves, and what the windows' surfaces do meanwhile.
//! Every device here is lost on purpose, on a clock the test moves.

use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use std::{cell::RefCell, rc::Rc, time::Duration};

use flui_engine::RasterPlacement;
use flui_engine::device::DeviceHealth;
use flui_engine::executor::SlotVisibility;
use flui_engine::surface::SurfaceState;
use flui_engine::testing::{ScriptedAnswer, ScriptedProbe, ScriptedSlots, SlotCall};
use flui_foundation::geometry::Offset;
use flui_foundation::{ManualClock, MonotonicClock as _, PresentationAddress};
use flui_interaction::events::make_down_event;
use flui_platform::{PlatformInput, input::pointer::PointerKind};
use flui_runtime::frame_failure::{DeviceRecovery, FrameFailureHandler, FrameFailureKind};
use flui_scheduler::ClockSource;
use web_time::Instant;

use super::RasterSlot;
use super::tests::{slot_of, window_placed};
use crate::app::runner::run_clock::{InstalledClock, install};
use crate::app::ui_runtime::UiRuntime;

const SECOND: Duration = Duration::from_secs(1);

/// The waits before the tries by the clock, in seconds.
const WAITS: [u64; 7] = [4, 8, 16, 32, 64, 128, 256];

/// How long a worker may take to answer before the test says it never will.
const WORKER_WAIT: Duration = Duration::from_secs(30);

/// A window whose GPU device the executor gave up on.
struct Window {
    runtime: UiRuntime,
    slot: RasterSlot,
    slots: ScriptedSlots,
    clock: ManualClock,
    /// Every device loss the application's handler was told of.
    reports: Rc<RefCell<Vec<DeviceRecovery>>>,
    _installed: InstalledClock,
}

impl Window {
    fn without_a_device() -> Self {
        let mut window = Self::shown();
        window.lose_the_device();
        window
    }

    fn shown() -> Self {
        let clock = ManualClock::new();
        let installed = install(ClockSource::Manual(clock.clone()));
        let (runtime, slot, slots) = window_placed(
            &flui_widgets::SizedBox::new(20.0, 20.0),
            RasterPlacement::Inline,
        );
        let reports = Rc::new(RefCell::new(Vec::new()));
        let seen = Rc::clone(&reports);
        runtime.set_frame_failure_handler(Some(FrameFailureHandler::new(move |report| {
            if let FrameFailureKind::DeviceLost { recovery, .. } = report.kind {
                seen.borrow_mut().push(recovery);
            }
        })));
        let mut window = Self {
            runtime,
            slot,
            slots,
            clock,
            reports,
            _installed: installed,
        };
        assert!(window.wake(), "the first frame presents");
        window
    }

    /// Lose the device where the executor cannot rebuild it, so it gives up at once.
    fn lose_the_device(&mut self) {
        self.slots.disallow_device_requests();
        self.slots.lose_device();
        self.runtime.mark_primary_needs_full_repaint();
        self.wake();
        self.slots.allow_device_requests();
        // The runtime learns of it with the next wake, as on a host that can rebuild.
        self.wake();
        assert!(
            matches!(self.slot.device, DeviceHealth::GivenUp { .. }),
            "{:?}",
            self.slot.device
        );
    }

    fn now(&self) -> Instant {
        self.clock.now()
    }

    /// One wake of the window, now; whether it presented.
    fn wake(&mut self) -> bool {
        let now = self.now();
        self.slot.pump(&mut self.runtime, now, None)
    }

    /// When the window next wakes the loop for its device, from now.
    fn wait(&self) -> Option<Duration> {
        let address = self.slot.address;
        self.slot
            .host
            .try_read(|host| host.window_deadline(address))
            .expect("the host is idle")
            .map(|at| at.saturating_duration_since(self.now()))
    }

    /// Whether a wake's gate counts the window as having work now.
    fn is_due(&self) -> bool {
        self.slot.frame_deadline().is_some()
    }

    /// Run the wakes a worker's answer asks for, until none is due.
    fn answers(&mut self) {
        // wall clock: a worker of the operating system runs meanwhile.
        let gives_up = std::time::Instant::now() + WORKER_WAIT;
        while !self.is_due() {
            assert!(std::time::Instant::now() < gives_up, "no answer came");
            std::thread::yield_now();
        }
        while self.is_due() {
            assert!(std::time::Instant::now() < gives_up, "the wakes go on");
            self.wake();
            // An ended worker's answer may be an instant behind it.
            std::thread::yield_now();
        }
    }

    /// Wake until `reached`, as the answer of a worker allows; how often `asked` counted during
    /// the last wake, which the worker's own word for its answer came before.
    fn wake_until(&mut self, asked: &AtomicUsize, reached: impl Fn(&Self) -> bool) -> usize {
        // wall clock: a worker of the operating system runs meanwhile.
        let gives_up = std::time::Instant::now() + WORKER_WAIT;
        let mut before = asked.load(Ordering::SeqCst);
        while !reached(self) {
            assert!(std::time::Instant::now() < gives_up, "{:?}", self.wait());
            std::thread::yield_now();
            before = asked.load(Ordering::SeqCst);
            self.wake();
        }
        asked.load(Ordering::SeqCst) - before
    }

    /// Move to the next deadline and run the wake it asks for.
    fn wake_at_the_deadline(&mut self) {
        let wait = self.wait().expect("a deadline");
        self.clock.advance(wait);
        self.wake();
    }

    /// Fail `tries` tries by the clock.
    fn fail_by_the_clock(&mut self, tries: usize) {
        for _ in 0..tries {
            self.slots.script_probe(ScriptedProbe::Nothing);
            self.wake_at_the_deadline();
            self.answers();
        }
    }

    /// The user touches the frozen picture.
    fn press(&mut self) {
        let press = make_down_event(Offset::new(5.0, 5.0), PointerKind::Touch).expect("finite");
        let presentation = self.slot.address.presentation_id;
        self.runtime.enter(|runtime| {
            runtime.handle_input_addressed(presentation, PlatformInput::Pointer(press));
        });
    }

    fn show(&self, visibility: SlotVisibility) {
        self.slot.host.set_visibility(self.slot.address, visibility);
    }

    /// The platform gives the window's surface back, or takes it.
    fn surface(&self, available: bool) {
        let address = self.slot.address;
        self.slot
            .host
            .try_with(|host| host.set_surface(address, available))
            .expect("the host is idle");
    }

    fn surface_state(&self) -> SurfaceState {
        let address = self.slot.address;
        self.slot
            .host
            .try_read(|host| {
                let placed = host.placed.as_ref().expect("placed");
                let slot = placed.slots.get(&address).expect("attached");
                let status = placed.sender.slot_status(slot.slot).expect("held");
                status.surface.state
            })
            .expect("the host is idle")
    }

    fn count(&self, wanted: fn(&SlotCall) -> bool) -> usize {
        self.slots
            .calls()
            .iter()
            .filter(|call| wanted(call))
            .count()
    }

    fn adoptions(&self) -> usize {
        self.count(|call| matches!(call, SlotCall::AdoptDevice))
    }

    fn restores(&self) -> usize {
        self.count(|call| matches!(call, SlotCall::Restore(_)))
    }

    fn abandoned_reports(&self) -> usize {
        self.reports
            .borrow()
            .iter()
            .filter(|recovery| recovery.is_abandoned())
            .count()
    }
}

/// Seven tries by the clock, each a longer wait after the last answer, then none; the gate of
/// a wake sees nothing due while a wait runs; and the application hears of the give-up once.
#[test]
fn the_clock_tries_seven_times_on_a_growing_delay() {
    let mut window = Window::without_a_device();
    for (tried, wait) in WAITS.into_iter().enumerate() {
        let wait = Duration::from_secs(wait);
        assert_eq!(window.wait(), Some(wait), "after {tried} tries");
        window
            .clock
            .advance(wait.saturating_sub(Duration::from_millis(1)));
        assert!(!window.is_due(), "a wait makes no wake draw a frame");
        window.wake();
        assert_eq!(window.slots.probes(), tried, "nothing is tried early");
        window.clock.advance(Duration::from_millis(1));
        assert!(window.is_due());
        window.slots.script_probe(ScriptedProbe::Nothing);
        window.wake();
        assert_eq!(window.slots.probes(), tried + 1);
        window.answers();
    }
    assert_eq!(
        window.wait(),
        None,
        "a device that is gone asks for no wake"
    );
    window.clock.advance(Duration::from_hours(1));
    window.wake();
    assert_eq!(window.slots.probes(), WAITS.len());
    assert_eq!(window.abandoned_reports(), 1, "{:?}", window.reports);
}

/// The first try whose driver answers brings the picture back, with nobody asking.
#[test]
fn a_driver_that_answers_shows_the_window_again() {
    let mut window = Window::without_a_device();
    window.fail_by_the_clock(1);
    window.wake_at_the_deadline();
    window.answers();
    assert_eq!(window.adoptions(), 1);
    assert_eq!(window.slot.device, DeviceHealth::Healthy);
    assert_eq!(window.surface_state(), SurfaceState::Attached);
    assert_eq!(window.runtime.primary_device_recovery(), None);
    assert_eq!(window.abandoned_reports(), 1);
}

/// A press tries at once. After an answer the next press waits for the end of two seconds, and
/// is not forgotten; it goes on working once the clock's tries are spent, without starting them
/// again.
#[test]
fn a_press_tries_at_once_and_then_after_a_pause() {
    let mut window = Window::without_a_device();
    window.press();
    window.slots.script_probe(ScriptedProbe::Nothing);
    window.wake();
    assert_eq!(window.slots.probes(), 1, "at once");
    window.answers();
    assert_eq!(
        window.wait(),
        Some(4 * SECOND),
        "the clock's wait starts over"
    );

    window.press();
    window.wake();
    assert_eq!(window.slots.probes(), 1, "tapping is not a loop");
    assert_eq!(window.wait(), Some(2 * SECOND));
    window.slots.script_probe(ScriptedProbe::Nothing);
    window.wake_at_the_deadline();
    assert_eq!(window.slots.probes(), 2);
    window.answers();

    window.fail_by_the_clock(WAITS.len());
    assert_eq!(window.wait(), None);
    window.clock.advance(3 * SECOND);
    window.press();
    window.slots.script_probe(ScriptedProbe::Nothing);
    window.wake();
    assert_eq!(window.slots.probes(), 3 + WAITS.len());
    window.answers();
    assert_eq!(window.wait(), None, "the clock's tries stay spent");
}

/// A frame the tree asks for is not an act of the user.
#[test]
fn a_frame_the_tree_asks_for_tries_nothing() {
    let mut window = Window::without_a_device();
    for _ in 0..3 {
        window.runtime.mark_primary_needs_full_repaint();
        window.runtime.wake_frame();
        window.wake();
        window.clock.advance(SECOND);
    }
    assert_eq!(window.slots.probes(), 0);
}

/// A resize and a window shown again are acts; a window told the size it has is not.
#[test]
fn a_resize_and_a_window_shown_again_try_at_once() {
    let mut window = Window::without_a_device();
    window.runtime.mark_primary_needs_full_repaint();
    window.wake();
    assert_eq!(window.slots.probes(), 0, "the same size is no act");
    window.slot.size = (300, 200);
    window.slots.script_probe(ScriptedProbe::Nothing);
    window.runtime.mark_primary_needs_full_repaint();
    window.wake();
    window.wake();
    assert_eq!(window.slots.probes(), 1, "a resize");
    window.answers();

    window.clock.advance(3 * SECOND);
    window.show(SlotVisibility::Hidden);
    window.show(SlotVisibility::Shown);
    assert!(window.is_due(), "a window shown again");
    window.wake();
    assert_eq!(window.slots.probes(), 2);
}

/// A window whose frames are off wakes the loop for no try.
#[test]
fn a_window_nobody_sees_wakes_the_loop_for_no_try() {
    let window = Window::without_a_device();
    let wakes = |runs_frames: bool| {
        window
            .slot
            .host
            .try_read(|host| host.wake_deadline(|_, at| runs_frames.then_some(at)))
            .expect("the host is idle")
    };
    assert_eq!(wakes(true), Some(window.now() + 4 * SECOND));
    assert_eq!(wakes(false), None);
}

/// A device lost again within five minutes goes on from the tries used; one that rendered for
/// longer has every try again.
#[test]
fn a_device_lost_again_soon_goes_on_from_the_tries_used() {
    let mut window = Window::without_a_device();
    window.fail_by_the_clock(2);
    window.wake_at_the_deadline();
    window.answers();
    assert_eq!(window.slot.device, DeviceHealth::Healthy);

    window.clock.advance(Duration::from_secs(299));
    window.lose_the_device();
    assert_eq!(window.wait(), Some(Duration::from_secs(WAITS[3])));
    window.wake_at_the_deadline();
    window.answers();
    assert_eq!(window.slot.device, DeviceHealth::Healthy);

    window.clock.advance(Duration::from_mins(5));
    window.lose_the_device();
    assert_eq!(window.wait(), Some(Duration::from_secs(WAITS[0])));
}

/// What a try came to when it brought no device, whichever step failed: the next wait of the
/// clock runs from there.
#[test]
fn a_try_that_fails_waits_for_the_next() {
    for failure in ["no device", "a panic", "an adoption that panics"] {
        let mut window = Window::without_a_device();
        match failure {
            "no device" => window.slots.script_probe(ScriptedProbe::Nothing),
            "a panic" => window.slots.script_probe(ScriptedProbe::Panic),
            _ => window.slots.script_rebuild(ScriptedAnswer::Panic),
        }
        window.wake_at_the_deadline();
        // The adoption's own panic is resumed by the wake that turned the executor.
        let mut caught = flui_foundation::panic::FirstPanic::new();
        caught.contain(|| window.answers());
        if caught.is_held() {
            assert_eq!(failure, "an adoption that panics");
            window.answers();
        }
        assert_eq!(window.wait(), Some(8 * SECOND), "{failure}");
        assert!(matches!(window.slot.device, DeviceHealth::GivenUp { .. }));
        assert_eq!(window.abandoned_reports(), 1, "{failure}");
        window.wake_at_the_deadline();
        window.answers();
        assert_eq!(window.slot.device, DeviceHealth::Healthy, "{failure}");
    }
}

/// A driver that does not answer holds no wake of the owner: after five seconds the try failed.
/// Once the worker ends the next try by the clock is brought forward, and spent.
#[test]
fn a_driver_that_hangs_is_not_waited_for() {
    let mut window = Window::without_a_device();
    let hang = window.slots.hold_next_probe();
    window.wake_at_the_deadline();
    assert_eq!(window.slots.probes(), 1);
    assert_eq!(window.wait(), Some(5 * SECOND), "the step's deadline");
    assert!(!window.is_due(), "a worker that asks makes nothing due");
    window.wake_at_the_deadline();
    assert_eq!(window.wait(), Some(8 * SECOND));

    drop(hang);
    // wall clock: the worker of the operating system ends.
    let gives_up = std::time::Instant::now() + WORKER_WAIT;
    while window.wait() == Some(8 * SECOND) {
        assert!(std::time::Instant::now() < gives_up, "the worker ends");
        std::thread::yield_now();
    }
    assert_eq!(window.wait(), Some(2 * SECOND), "the driver answers again");
    assert_eq!(window.adoptions(), 0, "a late answer is dropped");
    window.slots.script_probe(ScriptedProbe::Nothing);
    window.wake_at_the_deadline();
    window.answers();
    assert_eq!(window.slots.probes(), 2);
    assert_eq!(window.wait(), Some(16 * SECOND), "it was one of the seven");
}

/// A driver that answers every time after its deadline is asked seven times by the clock.
#[test]
fn a_driver_always_late_spends_the_tries() {
    let mut window = Window::without_a_device();
    for tried in 0..WAITS.len() {
        let hang = window.slots.hold_next_probe();
        window.wake_at_the_deadline();
        assert_eq!(window.slots.probes(), tried + 1);
        window.wake_at_the_deadline();
        let waits = window.wait();
        drop(hang);
        // wall clock: the worker of the operating system ends.
        let gives_up = std::time::Instant::now() + WORKER_WAIT;
        while waits.is_some() && window.wait() == waits {
            assert!(std::time::Instant::now() < gives_up, "the worker ends");
            std::thread::yield_now();
        }
    }
    assert_eq!(window.wait(), None);
    assert_eq!(window.adoptions(), 0);
}

/// With three workers still asking, a try asks nothing more.
#[test]
fn at_most_three_workers_hang() {
    let mut window = Window::without_a_device();
    let hangs = [(); 3].map(|()| {
        let hang = window.slots.hold_next_probe();
        window.wake_at_the_deadline();
        window.wake_at_the_deadline();
        hang
    });
    assert_eq!(window.slots.probes(), 3);
    window.wake_at_the_deadline();
    assert_eq!(window.slots.probes(), 3, "no fourth thread");
    assert_eq!(window.wait(), Some(Duration::from_secs(WAITS[4])));
    drop(hangs);
}

/// Adapters wait for a window that gives a surface, and that wait is no failure.
#[test]
fn adapters_wait_for_a_window_with_a_surface() {
    let mut window = Window::without_a_device();
    window.surface(false);
    window.slots.script_probe(ScriptedProbe::Adapters);
    window.wake_at_the_deadline();
    window.answers();
    assert_eq!(window.wait(), None, "no window can tell what presents");
    window.clock.advance(Duration::from_mins(1));
    window.surface(true);
    assert!(window.is_due());
    window.wake();
    // The no-op adapters present to no window, so the try ends there.
    window.answers();
    assert_eq!(window.wait(), Some(8 * SECOND));
    assert_eq!(window.slots.probes(), 1, "one try");
}

/// A window given back while the device is given up gets no surface from the old device's
/// factory: its return is an act, and the next device's factory makes the surface.
#[test]
fn a_window_given_back_gets_its_surface_from_the_next_device() {
    let mut window = Window::without_a_device();
    window.surface(false);
    let before = window.restores();
    window.surface(true);
    assert_eq!(window.restores(), before);
    assert!(window.is_due(), "given back is an act");
    window.slots.script_probe(ScriptedProbe::Nothing);
    window.wake();
    window.answers();
    assert_eq!(window.restores(), before, "not on the given-up device");

    window.wake_at_the_deadline();
    window.answers();
    assert_eq!(window.surface_state(), SurfaceState::Attached);
    let calls = window.slots.calls();
    let last = |wanted: fn(&SlotCall) -> bool| calls.iter().rposition(wanted).expect("called");
    assert!(
        last(|call| matches!(call, SlotCall::AdoptDevice))
            < last(|call| matches!(call, SlotCall::Restore(_))),
        "{calls:?}"
    );
    assert_eq!(
        window.count(|call| matches!(call, SlotCall::RebuildDevice)),
        0,
        "nothing is rebuilt in place"
    );
}

/// The application's request tries without the pause of an act, leaves a healthy device alone,
/// and an answer without a device tells it so, once.
#[test]
fn the_application_is_told_what_its_request_came_to() {
    let mut window = Window::shown();
    assert!(!window.runtime.retry_render_device(), "a device renders");
    window.lose_the_device();
    window.fail_by_the_clock(1);

    window.slots.script_probe(ScriptedProbe::Nothing);
    assert!(window.runtime.retry_render_device());
    window.wake();
    assert_eq!(window.slots.probes(), 2, "without the two seconds");
    window.answers();
    assert_eq!(window.abandoned_reports(), 2, "its answer");
    window.wake();
    assert_eq!(window.abandoned_reports(), 2);
    assert_eq!(window.slots.probes(), 2, "answered once");

    let hold = window.slots.hold_next_probe();
    assert!(window.runtime.retry_render_device());
    window.wake();
    window.runtime.retry_render_device();
    window.wake();
    assert_eq!(window.slots.probes(), 3, "one try answers both requests");
    drop(hold);
    window.answers();
    assert_eq!(window.slot.device, DeviceHealth::Healthy);
}

/// A window whose handles the platform took back, or whose platform code panics when asked.
struct NoHandle {
    panics: bool,
}

impl raw_window_handle::HasWindowHandle for NoHandle {
    fn window_handle(
        &self,
    ) -> Result<raw_window_handle::WindowHandle<'_>, raw_window_handle::HandleError> {
        assert!(!self.panics, "scripted window handle panic");
        Err(raw_window_handle::HandleError::Unavailable)
    }
}

impl raw_window_handle::HasDisplayHandle for NoHandle {
    fn display_handle(
        &self,
    ) -> Result<raw_window_handle::DisplayHandle<'_>, raw_window_handle::HandleError> {
        assert!(!self.panics, "scripted display handle panic");
        Err(raw_window_handle::HandleError::Unavailable)
    }
}

impl flui_platform::SurfaceTarget for NoHandle {
    fn pre_present_notify(
        &self,
        _: Option<flui_foundation::FrameStamp>,
        _: flui_platform::SwapChainStatistics,
    ) {
    }

    fn keep_past_close(&self) {}
}

impl Window {
    /// Put `target` where the surfaces of the window at `address` are made.
    fn make_surfaces_over(&self, address: PresentationAddress, target: NoHandle) {
        self.slot
            .host
            .try_with(|host| {
                let placed = host.placed.as_mut().expect("placed");
                let slot = placed.slots.get_mut(&address).expect("attached");
                slot.surface_target = Arc::new(target);
            })
            .expect("the host is idle");
    }

    /// Whether a worker nobody waits for is done with the driver.
    fn a_worker_ended(&self) -> bool {
        self.slot
            .host
            .try_read(|host| {
                let placed = host.placed.as_ref().expect("placed");
                placed.device_return.a_hung_worker_ended()
            })
            .expect("the host is idle")
    }

    /// Another window of the same context, on a runtime of its own, and the frames it was asked
    /// for from outside.
    fn beside(&self) -> (UiRuntime, RasterSlot, Arc<AtomicUsize>) {
        let runtime = UiRuntime::for_test();
        runtime
            .attach_root_widget(&flui_widgets::SizedBox::new(20.0, 20.0))
            .expect("the root attaches");
        let asked = Arc::new(AtomicUsize::new(0));
        let slot = slot_of(&runtime, self.slot.host.clone());
        let counted = Arc::clone(&asked);
        self.slot
            .host
            .try_with(|host| {
                let placed = host.placed.as_mut().expect("placed");
                let record = placed.slots.get_mut(&slot.address).expect("attached");
                record.redraw = Some(Arc::new(move || {
                    counted.fetch_add(1, Ordering::SeqCst);
                }));
                placed.redraws.follow(&placed.slots);
            })
            .expect("the host is idle");
        (runtime, slot, asked)
    }
}

/// Two windows share the device: the one whose frames neither lost it nor brought it back is
/// asked for a frame at the give-up and at the return, and that frame, which nothing else calls
/// for, freezes it and draws it again.
#[test]
fn a_window_beside_hears_of_the_give_up_and_of_the_return() {
    let mut window = Window::shown();
    let (mut runtime, mut slot, asked) = window.beside();
    let now = window.now();
    assert!(slot.pump(&mut runtime, now, None), "both are shown");
    assert_eq!(slot.frame_deadline(), None, "and idle");

    let before = asked.load(Ordering::SeqCst);
    window.lose_the_device();
    assert!(
        asked.load(Ordering::SeqCst) > before,
        "asked at the give-up"
    );
    assert!(slot.frame_deadline().is_some());
    slot.pump(&mut runtime, now, None);
    assert!(
        runtime
            .primary_device_recovery()
            .is_some_and(DeviceRecovery::is_abandoned)
    );
    assert_eq!(slot.frame_deadline(), None, "told once");

    window.wake_at_the_deadline();
    // Only the first window's frames take the answer.
    let told = window.wake_until(&asked, |window| window.slot.device == DeviceHealth::Healthy);
    assert!(told > 0, "asked at the return");
    assert!(slot.frame_deadline().is_some());
    let now = window.now();
    assert!(slot.pump(&mut runtime, now, None), "drawn again");
    assert_eq!(runtime.primary_device_recovery(), None);
}

/// The window whose application asked is told its answer, whichever window's frame took it.
#[test]
fn a_refusal_taken_by_another_windows_frame_reaches_the_window_that_asked() {
    let mut window = Window::shown();
    let (mut runtime, mut slot, asked) = window.beside();
    let now = window.now();
    slot.pump(&mut runtime, now, None);
    window.lose_the_device();
    slot.pump(&mut runtime, now, None);
    window.slots.script_probe(ScriptedProbe::Nothing);
    assert!(runtime.retry_render_device());
    slot.pump(&mut runtime, now, None);
    assert_eq!(window.slots.probes(), 1);
    assert!(
        !runtime
            .primary_device_recovery()
            .is_some_and(DeviceRecovery::is_abandoned),
        "awaited"
    );
    let told = window.wake_until(&asked, |window| window.wait() == Some(4 * SECOND));
    assert!(told > 0);
    assert!(slot.frame_deadline().is_some(), "its answer is due");
    slot.pump(&mut runtime, now, None);
    assert!(
        runtime
            .primary_device_recovery()
            .is_some_and(DeviceRecovery::is_abandoned)
    );
    assert_eq!(slot.frame_deadline(), None);
}

/// Platform code that panics in the owner's step of a try fails that try, so it neither repeats
/// at once nor holds back the last of the seven.
#[test]
fn a_panic_in_the_owners_step_is_a_failed_try() {
    let mut window = Window::without_a_device();
    let address = window.slot.address;
    window.make_surfaces_over(address, NoHandle { panics: true });
    window.slots.script_probe(ScriptedProbe::Adapters);
    assert!(window.runtime.retry_render_device(), "the application asks");
    window.wake();
    let mut caught = flui_foundation::panic::FirstPanic::new();
    caught.contain(|| window.answers());
    assert!(caught.is_held(), "the wake that ran it resumes the panic");
    window.answers();
    assert_eq!(window.wait(), Some(4 * SECOND));
    assert_eq!(window.slots.probes(), 1);
    assert_eq!(
        window.abandoned_reports(),
        2,
        "and the application hears that its request failed"
    );
}

/// A window whose surface target is gone tells nothing of the adapters, and the next window is
/// asked, whichever the host comes to first.
#[test]
fn adapters_are_shown_to_a_window_that_still_gives_a_surface() {
    for first_is_gone in [true, false] {
        let mut window = Window::shown();
        let (_runtime, slot, _asked) = window.beside();
        window.lose_the_device();
        let gone = if first_is_gone {
            window.slot.address
        } else {
            slot.address
        };
        window.make_surfaces_over(gone, NoHandle { panics: false });
        window.slots.script_probe(ScriptedProbe::Adapters);
        window.wake_at_the_deadline();
        // The no-op adapters present to no window, and the driver says so from a second worker:
        // that ends the try. wall clock: workers of the operating system run meanwhile.
        let gives_up = std::time::Instant::now() + WORKER_WAIT;
        while window.wait() != Some(8 * SECOND) {
            assert!(
                std::time::Instant::now() < gives_up,
                "{first_is_gone}: {:?}",
                window.wait()
            );
            window.wake();
            std::thread::yield_now();
        }
    }
}

/// A press while the driver is asked is for the next try, should this one come to nothing.
#[test]
fn a_press_during_a_try_is_not_lost() {
    let mut window = Window::without_a_device();
    let hang = window.slots.hold_next_probe();
    window.wake_at_the_deadline();
    window.press();
    window.wake();
    assert_eq!(window.slots.probes(), 1);
    assert_eq!(window.wait(), Some(5 * SECOND));
    window.wake_at_the_deadline();
    assert_eq!(window.wait(), Some(2 * SECOND), "the pause of an act");
    drop(hang);
}

/// A worker that ends while a later try runs says that the driver answers again: should that try
/// fail, the next comes sooner.
#[test]
fn a_driver_that_answers_during_a_later_try_brings_the_next_forward() {
    let mut window = Window::without_a_device();
    let first = window.slots.hold_next_probe();
    window.wake_at_the_deadline();
    window.wake_at_the_deadline();
    let second = window.slots.hold_next_probe();
    window.wake_at_the_deadline();
    assert_eq!(window.slots.probes(), 2);
    drop(first);
    // wall clock: the worker of the operating system ends while the second try runs.
    let gives_up = std::time::Instant::now() + WORKER_WAIT;
    while !window.a_worker_ended() {
        assert!(std::time::Instant::now() < gives_up, "the worker ends");
        std::thread::yield_now();
    }
    window.wake();
    window.wake_at_the_deadline();
    assert_eq!(window.wait(), Some(2 * SECOND));
    drop(second);
}

/// A window nobody sees runs no frame, and hears all the same that another's frames lost the
/// device and brought it back: until it does, it owes the surface it keeps no picture.
#[test]
fn a_covered_window_hears_of_the_device_without_a_frame() {
    let mut window = Window::shown();
    let (mut runtime, mut slot, _asked) = window.beside();
    slot.pump(&mut runtime, window.now(), None);
    slot.show(&mut runtime, false);
    window.lose_the_device();
    slot.show(&mut runtime, false);
    assert!(
        runtime
            .primary_device_recovery()
            .is_some_and(DeviceRecovery::is_abandoned)
    );
    window.wake_at_the_deadline();
    window.answers();
    assert_eq!(window.slot.device, DeviceHealth::Healthy);
    slot.show(&mut runtime, false);
    assert_eq!(runtime.primary_device_recovery(), None);
    assert!(runtime.has_pending_tree_work(), "drawn whole when it is");
}
