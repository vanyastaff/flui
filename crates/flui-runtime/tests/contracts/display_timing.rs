//! What reads the display's refresh period once the host has delivered it
//! (ADR-0236): the frame span's period, the pointer resampler's window, the
//! refresh-interval metric and the haptic frame deadline. Each row delivers a
//! display through the host's own observation and reads the consequence
//! through the public runtime.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use flui_foundation::{ManualClock, MonotonicClock as _, PresentationAddress};
use flui_interaction::pointer::DEFAULT_SAMPLE_PERIOD;
use flui_platform::{DisplayKey, DisplayRegistry, PlatformWindow, RefreshPeriod, WindowDisplay};
use flui_runtime::owner::{
    DisplayUpdate, InputOutcome, OwnerHost, PresentationDispatcher, WindowObservation,
};

use crate::HostInputExt as _;
use crate::motion_tracks::{Cadences, Slid};
use flui_runtime::presentation::PresentationWindow;
use flui_runtime::pump::SampledClock;
use flui_runtime::sink::TracksDrawn;
use flui_runtime::testing::ScriptedHost;
use flui_runtime::ui_runtime::{DEFAULT_REFRESH_PERIOD, RuntimeHostServices, UiRuntime};

/// An owner whose frames pump the runtime at the instant the test chose.
struct Effects {
    frame_at: Cell<Option<web_time::Instant>>,
    /// The cadence of each scene its frames submitted.
    submitted: RefCell<Cadences>,
}

impl Effects {
    fn host(self: &Rc<Self>) -> ScriptedHost {
        let effects = Rc::clone(self);
        ScriptedHost::new().on_frame(move |_, _, runtime| {
            let at = effects.frame_at.take().expect("a frame was asked for");
            let sink = &mut *effects.submitted.borrow_mut();
            let _ = runtime.pump(&mut SampledClock(at), sink);
        })
    }
}

fn runtime_on(window: PresentationWindow) -> UiRuntime {
    UiRuntime::try_new(
        window,
        1.0,
        RuntimeHostServices::new(
            Arc::new(|| {}),
            Arc::new(std::sync::atomic::AtomicBool::new(false)),
            &flui_painting::FontCollection::new(),
            flui_scheduler::ClockSource::Platform,
        ),
    )
    .expect("runtime")
}

struct Rig {
    owner: OwnerHost,
    address: PresentationAddress,
    effects: Rc<Effects>,
    host: ScriptedHost,
    window: PresentationDispatcher,
    displays: DisplayRegistry,
}

fn rig_with(window: PresentationWindow) -> Rig {
    rig_of(runtime_on(window))
}

fn rig_of(runtime: UiRuntime) -> Rig {
    let owner = OwnerHost::new();
    let address = owner
        .publication(owner.prepare_runtime(runtime))
        .expect("publish")
        .commit();
    let window = owner.presentation_dispatcher(address).expect("window");
    let effects = Rc::new(Effects {
        frame_at: Cell::new(None),
        submitted: RefCell::new(Cadences(Vec::new(), TracksDrawn::OnCadence)),
    });
    Rig {
        owner,
        address,
        host: effects.host(),
        effects,
        window,
        displays: DisplayRegistry::new(),
    }
}

fn rig() -> Rig {
    rig_with(crate::owner_publication::window())
}

fn period(micros: u64) -> RefreshPeriod {
    RefreshPeriod::try_from(Duration::from_micros(micros)).expect("a valid period")
}

impl Rig {
    fn display(&self, key: u64, micros: Option<u64>) -> WindowDisplay {
        WindowDisplay::new(
            self.displays.mint(&DisplayKey::Injected(key)).expect("id"),
            micros.map(period),
        )
    }

    /// Deliver `display` to the primary presentation.
    fn deliver(&self, display: Option<WindowDisplay>) {
        self.deliver_to(&self.window, display);
    }

    fn deliver_to(&self, window: &PresentationDispatcher, display: Option<WindowDisplay>) {
        assert_eq!(
            window.observe(
                WindowObservation::Display(DisplayUpdate::new(display)),
                &self.host,
            ),
            Ok(InputOutcome::Handled)
        );
    }

    /// Read something off the primary presentation's runtime.
    fn read<T: 'static>(
        &self,
        read: impl FnOnce(&UiRuntime, PresentationAddress) -> T + 'static,
    ) -> T {
        let address = self.address;
        let out = Rc::new(RefCell::new(None));
        let slot = Rc::clone(&out);
        self.window
            .test_callback(
                Box::new(move |runtime| *slot.borrow_mut() = Some(read(runtime, address))),
                &self.host,
            )
            .expect("read the runtime");
        out.borrow_mut().take().expect("read synchronously")
    }

    /// The display period the scheduler labelled a frame with, after one
    /// frame ran.
    fn period_after_a_frame(&self) -> Duration {
        self.period_after(flui_platform::FrameRequest::new(crate::VSYNC))
    }

    /// The same of the frame that the host asks for with `request`.
    fn period_after(&self, request: flui_platform::FrameRequest) -> Duration {
        self.frame(request, web_time::Instant::now());
        self.read(|runtime, _| runtime.scheduler().frame_interval())
    }

    /// The host asks for a frame with `request`, which runs at `at`.
    fn frame(&self, request: flui_platform::FrameRequest, at: web_time::Instant) {
        self.effects.frame_at.set(Some(at));
        self.owner
            .frame_dispatcher(self.address)
            .expect("frame authority")
            .deliver(request, &self.host)
            .expect("frame");
    }
}

const FAST_US: u64 = 8_333;
const SLOW_US: u64 = 1_000_000;

#[test]
fn frame_period_follows_the_current_display() {
    for micros in [FAST_US, SLOW_US] {
        let rig = rig();
        let display = rig.display(1, Some(micros));
        rig.deliver(Some(display));
        assert_eq!(
            rig.period_after_a_frame(),
            Duration::from_micros(micros),
            "the frame on a {micros} us display"
        );
    }
}

#[test]
fn shared_frame_period_is_the_shortest_one() {
    // One runtime serving a slow window and a fast window labels its frame with
    // the faster one, whichever window the frame happens to belong to.
    for fast_first in [true, false] {
        let rig = rig();
        let second = rig
            .owner
            .prepare_presentation(rig.address, crate::owner_publication::window())
            .expect("second presentation");
        let second = rig.owner.publication(second).expect("publish").commit();
        let second = rig
            .owner
            .presentation_dispatcher(second)
            .expect("second window");
        let (fast, slow) = (rig.display(1, Some(FAST_US)), rig.display(2, Some(SLOW_US)));
        let (first_display, second_display) = if fast_first {
            (fast, slow)
        } else {
            (slow, fast)
        };
        rig.deliver_to(&rig.window, Some(first_display));
        rig.deliver_to(&second, Some(second_display));
        assert_eq!(
            rig.period_after_a_frame(),
            Duration::from_micros(FAST_US),
            "the period followed the slower window (fast window first: {fast_first})"
        );
    }
}

#[test]
fn a_hidden_window_does_not_set_the_shared_frame_period() {
    // A minimised window on a fast display is not produced for, so the frames
    // of the visible window beside it carry the visible window's period.
    let rig = rig();
    let hidden = rig
        .owner
        .prepare_presentation(rig.address, crate::owner_publication::window())
        .expect("second presentation");
    let hidden = rig.owner.publication(hidden).expect("publish").commit();
    let hidden = rig
        .owner
        .presentation_dispatcher(hidden)
        .expect("second window");
    rig.deliver_to(&rig.window, Some(rig.display(2, Some(SLOW_US))));
    rig.deliver_to(&hidden, Some(rig.display(1, Some(FAST_US))));
    assert_eq!(
        hidden.observe(WindowObservation::Visibility(false), &rig.host),
        Ok(InputOutcome::Handled)
    );
    assert_eq!(
        rig.period_after_a_frame(),
        Duration::from_micros(SLOW_US),
        "the hidden window's faster display does not label the visible window's frame"
    );
}

#[test]
fn frame_aligned_resampling_window_follows_the_display_period() {
    let rig = rig();
    let window_of = |rig: &Rig| rig.read(|runtime, _| runtime.gestures().sample_period());
    assert_eq!(
        window_of(&rig),
        DEFAULT_SAMPLE_PERIOD,
        "a presentation with no display starts on the 60 Hz window"
    );
    rig.deliver(Some(rig.display(1, Some(8_333))));
    assert_eq!(
        window_of(&rig),
        Duration::from_micros(8_333),
        "a 120 Hz display left the resampling window at 60 Hz"
    );
    rig.deliver(None);
    assert_eq!(
        window_of(&rig),
        DEFAULT_REFRESH_PERIOD,
        "a window moved to an unknown display kept the previous window"
    );
}

#[test]
fn frame_aligned_resampling_lookback_scales_at_120hz() {
    use flui_foundation::geometry::Offset;
    use flui_interaction::events::{
        PointerEventExt as _, PointerKind, make_down_event_for_id, make_move_event_for_id,
    };
    use flui_interaction::ids::{InputSurface, PointerId};
    use flui_platform::input::pointer::{PointerEvent, PointerMove};
    use flui_platform::{EventTime, PlatformInput};

    let clock = ManualClock::new();
    let runtime = UiRuntime::try_new(
        crate::owner_publication::window(),
        1.0,
        RuntimeHostServices::new(
            Arc::new(|| {}),
            Arc::new(std::sync::atomic::AtomicBool::new(false)),
            &flui_painting::FontCollection::new(),
            flui_scheduler::ClockSource::Manual(clock.clone()),
        ),
    )
    .expect("runtime");
    let rig = rig_of(runtime);
    rig.deliver(Some(rig.display(1, Some(8_333))));

    let pid = PointerId::new(std::num::NonZeroU64::new(1).expect("nonzero"));
    let seen_x = Rc::new(RefCell::new(Vec::<f64>::new()));
    let seen_cb = Rc::clone(&seen_x);
    rig.read(move |runtime, _| {
        runtime
            .gestures()
            .set_resampling_enabled(true)
            .expect("enable resampling");
        runtime.gestures().pointer_router().add_route(
            pid,
            Rc::new(move |event: &PointerEvent| {
                if let PointerEvent::Move(_) = event
                    && let Some(pos) = event.position()
                {
                    seen_cb.borrow_mut().push(pos.dx);
                }
            }),
        );
    });

    let timed = |mut event: PointerEvent, ms: u64| -> PointerEvent {
        let time = EventTime::from_nanos(ms * 1_000_000);
        match &mut event {
            PointerEvent::Down(down) => down.sample.time = time,
            PointerEvent::Move(movement) => {
                let mut sample = *movement.current();
                sample.time = time;
                *movement = PointerMove::new(movement.pointer, movement.buttons, sample);
            }
            _ => {}
        }
        event
    };

    let down = timed(
        make_down_event_for_id(pid, Offset::new(0.0, 0.0), PointerKind::Touch).expect("down"),
        1,
    );
    let _ = rig.owner.dispatch_input_on(
        rig.address,
        InputSurface::Window,
        PlatformInput::Pointer(down),
        &rig.host,
    );

    clock.advance(Duration::from_millis(10));
    let m1 = timed(
        make_move_event_for_id(pid, Offset::new(10.0, 0.0), PointerKind::Touch).expect("m1"),
        10,
    );
    let _ = rig.owner.dispatch_input_on(
        rig.address,
        InputSurface::Window,
        PlatformInput::Pointer(m1),
        &rig.host,
    );

    clock.advance(Duration::from_millis(30));
    let m2 = timed(
        make_move_event_for_id(pid, Offset::new(40.0, 0.0), PointerKind::Touch).expect("m2"),
        40,
    );
    let _ = rig.owner.dispatch_input_on(
        rig.address,
        InputSurface::Window,
        PlatformInput::Pointer(m2),
        &rig.host,
    );

    // Pump at t = 50 ms on a 120 Hz display: scaled lookback is ~21.67 ms
    // (sample at ~28.33 ms -> x ~= 28.33), whereas a fixed 38 ms lookback
    // would sample at 12 ms -> x ~= 12.0.
    clock.advance(Duration::from_millis(10));
    rig.frame(
        flui_platform::FrameRequest::new(EventTime::from_nanos(50 * 1_000_000)),
        clock.now(),
    );

    let samples = seen_x.borrow();
    assert!(
        samples.iter().any(|&x| (25.0..=32.0).contains(&x)),
        "120 Hz frame-aligned resampling should sample near ~28.3 ms (21.7 ms lookback), got {samples:?}"
    );
}

/// A host that shows each frame for several refreshes says so with the request: the runtime
/// goes by that until a request says nothing, or the window is on another display.
#[test]
fn an_interval_the_host_told_stands_before_the_display_period() {
    let rig = rig();
    let request = flui_platform::FrameRequest::new(crate::VSYNC);
    let (saving, told) = (period(2 * FAST_US), Duration::from_micros(2 * FAST_US));
    let paces = |rig: &Rig| {
        rig.read(|runtime, address| {
            let interval = runtime.frame_interval(address.presentation_id);
            (interval, runtime.gestures().sample_period())
        })
    };
    rig.deliver(Some(rig.display(1, Some(FAST_US))));
    assert_eq!(rig.period_after(request.interval(saving)), told);
    assert_eq!(paces(&rig), (told, told));

    let each_refresh = Duration::from_micros(FAST_US);
    assert_eq!(rig.period_after(request), each_refresh);
    assert_eq!(paces(&rig), (each_refresh, each_refresh));

    let _ = rig.period_after(request.interval(saving));
    let slower = Duration::from_millis(20);
    rig.deliver(Some(rig.display(2, Some(20_000))));
    assert_eq!(
        paces(&rig),
        (slower, slower),
        "what the host told was of the display before"
    );
}

/// A window that moves to a display of another refresh rate submits its scene again while a track
/// of it moves, with the interval of the new display: the raster side would go on at the old one.
///
/// Red-check: state the interval again neither as the display changes nor with the next frame's
/// request, and it submits none.
/// ```diff
/// src/ui_runtime/display.rs
/// -        presentation.pace.moves_to(display);
/// -        Self::restate_track_interval(presentation);
/// +        presentation.pace.moves_to(display);
/// @@
/// -            Self::sample_pointers_each(presentation, interval_of(presentation));
/// -        }
/// -        Self::restate_track_interval(presentation);
/// +            Self::sample_pointers_each(presentation, interval_of(presentation));
/// +        }
/// ```
#[test]
fn a_moving_track_is_told_of_another_display() {
    let host = ManualClock::new();
    let mut before = Cadences(Vec::new(), TracksDrawn::OnCadence);
    let rig = rig_of(Slid::default().sliding(&host, &mut before));
    let frame = || {
        host.advance(DEFAULT_REFRESH_PERIOD);
        let request = flui_platform::FrameRequest::new(crate::event_at(&host, host.now()));
        rig.frame(request, host.now());
        let mut submitted = rig.effects.submitted.borrow_mut();
        let stated = submitted.0.drain(..).flatten();
        stated.map(|cadence| cadence.interval()).collect::<Vec<_>>()
    };
    assert_eq!(frame(), []);
    rig.deliver(Some(rig.display(1, Some(FAST_US))));
    assert_eq!(frame(), [Duration::from_micros(FAST_US)]);
    assert_eq!(frame(), []);
}

#[test]
fn unknown_refresh_period_uses_the_60_hz_fallback() {
    let rig = rig();
    let interval =
        |rig: &Rig| rig.read(|runtime, address| runtime.frame_interval(address.presentation_id));
    assert_eq!(
        interval(&rig),
        DEFAULT_REFRESH_PERIOD,
        "before any delivery"
    );
    rig.deliver(Some(rig.display(1, Some(8_333))));
    assert_eq!(interval(&rig), Duration::from_micros(8_333));
    // A display that reports no period is a known display with an unknown period.
    rig.deliver(Some(rig.display(2, None)));
    assert_eq!(interval(&rig), DEFAULT_REFRESH_PERIOD);
    rig.deliver(Some(rig.display(1, Some(8_333))));
    rig.deliver(None);
    assert_eq!(
        interval(&rig),
        DEFAULT_REFRESH_PERIOD,
        "a window on an unknown display kept the previous period"
    );
    assert_eq!(DEFAULT_REFRESH_PERIOD, Duration::from_micros(16_667));
}

/// A frame-aligned haptic queued on a display gets that display's deadline:
/// the factor times its period, read again after the window moves. The
/// runtime's next wake is the earliest of its deadlines, so a request moves
/// it only when its own deadline is the earliest.
#[test]
fn haptic_frame_deadline_follows_the_display() {
    use flui_platform::HapticFeedback;
    use flui_platform::haptics::{HapticOutcome, HapticRequest, HapticTiming};

    // Two periods of a one-second display end after 900 ms, so that request
    // never wakes the runtime before its other wakes or that bound; two
    // periods of a 120 Hz display end before 50 ms (as do two 60 Hz frames,
    // the deadline of a display read as unknown, which the first half tells
    // apart).
    const SLOW_US: u64 = 1_000_000;
    const FAST_US: u64 = 8_333;
    const SLOW_BOUND: Duration = Duration::from_millis(900);
    const FAST_BOUND: Duration = Duration::from_millis(50);
    let rig = rig();
    // The next wake before and after one request is queued, and when.
    let queue = |rig: &Rig| {
        rig.read(|runtime, _| {
            let before = runtime.next_wake();
            let handle = runtime
                .widgets()
                .with_build_owner(|owner| owner.capabilities().haptics.clone())
                .expect("the presentation installs its haptics");
            let queued = web_time::Instant::now();
            let outcome = handle.perform(
                HapticFeedback::Drop,
                HapticRequest::new(HapticTiming::FramePresented),
            );
            assert!(matches!(outcome, HapticOutcome::Queued(_)), "{outcome:?}");
            let after = runtime
                .next_wake()
                .expect("a queued request wakes the runtime at its deadline");
            (before, queued, after)
        })
    };

    rig.deliver(Some(rig.display(1, Some(SLOW_US))));
    let (before, queued, after) = queue(&rig);
    let earliest_other = before.map_or(queued + SLOW_BOUND, |wake| wake.min(queued + SLOW_BOUND));
    assert!(
        after >= earliest_other,
        "a request on a one-second display woke the runtime after {:?}",
        after.saturating_duration_since(queued)
    );

    rig.deliver(Some(rig.display(2, Some(FAST_US))));
    let (_, queued, after) = queue(&rig);
    assert!(
        after <= queued + FAST_BOUND,
        "after a move to a 120 Hz display a request woke the runtime after {:?}",
        after.saturating_duration_since(queued)
    );
}

#[test]
fn display_change_runs_the_dpi_geometry_barrier() {
    // A window that counts how often the gesture geometry was re-read.
    let reads = Rc::new(Cell::new(0_usize));
    let window: Rc<dyn PlatformWindow> = Rc::new(
        flui_platform::testing::MockWindow::over(
            flui_native::headless_platform()
                .open_window(
                    flui_platform::WindowOptions::default(),
                    flui_testing::window_handler::RecordingWindowHandler::new(),
                )
                .expect("headless window"),
        )
        .with_gesture_geometry(Ok(None))
        .with_observer({
            let reads = Rc::clone(&reads);
            move |call| {
                if matches!(call, flui_platform::testing::WindowCall::GestureGeometry) {
                    reads.set(reads.get() + 1);
                }
            }
        }),
    );
    // The presentation holds its window weakly; the platform keeps it alive.
    let _platform_keeps_the_window = Rc::clone(&window);
    let rig = rig_with(PresentationWindow::new(window, None));
    let count = || reads.get();
    let before = count();

    rig.deliver(Some(rig.display(1, Some(8_333))));
    assert!(
        count() > before,
        "a new display did not re-read the gesture geometry"
    );

    let settled = count();
    rig.deliver(Some(rig.display(1, Some(8_333))));
    assert_eq!(
        count(),
        settled,
        "an unchanged display re-read the geometry"
    );
}
