//! The host's display delivery (ADR-0236), driven end to end through the
//! headless platform: injected displays and changes, real installed windows,
//! real owner turns. Declared in `owner_dispatch.rs` through `#[path]` because
//! the host it exercises is private to the runner.

use crate::app::runner::RunRaising as _;
use crate::app::runner::window_routes::OwnerOpenRouted as _;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use flui_native::Platform as _;
use flui_native::testing::{
    DisplayChange, DisplaySpec, HeadlessDisplayControls, HeadlessHostWindow, HeadlessOwnerTurns,
    HeadlessPlatform,
};
use flui_platform::PlatformWindow;
use flui_platform::{DisplayId, DisplaySnapshot, WindowDisplay};

use super::super::host::{
    OwnerHostClearGuard, build_ui_runtime, install_owner_platform, refresh_displays_with,
    with_owner_platform,
};
use super::*;
use crate::hold::hold_for;

const LEFT: usize = 0;
const RIGHT: usize = 1;

/// A booted headless host with two displays: the left one runs 16 ms frames,
/// the right one reports no period.
struct Rig {
    controls: HeadlessDisplayControls,
    turns: HeadlessOwnerTurns,
    ids: Vec<DisplayId>,
    _clear: OwnerHostClearGuard,
}

fn boot() -> Rig {
    let clear = OwnerHostClearGuard::arm();
    let platform = HeadlessPlatform::new().with_displays(vec![
        DisplaySpec::new("Left", 1920, 1080).refresh_period(Duration::from_millis(16)),
        DisplaySpec::new("Right", 2560, 1440),
    ]);
    let controls = platform.display_controls();
    let turns = platform.owner_turns();
    let ids = platform
        .display_snapshot()
        .expect("snapshot")
        .displays()
        .iter()
        .map(|display| display.id)
        .collect();
    Box::new(platform)
        .run_raising(crate::app::runner::app_handler(|owner| {
            install_owner_platform(owner);
            Ok(())
        }))
        .expect("headless run");
    Rig {
        controls,
        turns,
        ids,
        _clear: clear,
    }
}

impl Rig {
    fn period(&self, index: usize, millis: u64) {
        self.controls
            .simulate_display_change(
                self.ids[index],
                DisplayChange::RefreshPeriod(Some(Duration::from_millis(millis))),
            )
            .expect("change a display");
    }

    fn accepted() -> Option<DisplaySnapshot> {
        APP_RUNTIME.with(|slot| slot.borrow().installed_host.displays().snapshot())
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        teardown_platform_ui_runtime();
    }
}

/// An installed window: its native handle, its presentation, and what the
/// presentation asked of the window.
struct Win {
    native: HeadlessHostWindow,
    /// The platform keeps its windows alive; the headless one does not, so the
    /// test does.
    window: Rc<dyn PlatformWindow>,
    dispatcher: PresentationDispatcher,
    /// Redraws the window was asked for.
    redraws: Arc<AtomicUsize>,
    /// While set, the window's frame route panics: the window answers the
    /// frame `FrameOutcome::Failed`.
    fail_redraw: Arc<AtomicBool>,
}

fn open_test_window(rig: &Rig, display: Option<usize>) -> Win {
    install_window(rig, display, None).0
}

/// A window whose frame driver is the deadline seam over `deadlines`: a frame
/// delivered to it arms the pacing fallback the way a pump that presented
/// nothing does, and the host's wake-deadline query reads it back.
fn open_paced_window(
    rig: &Rig,
    display: Option<usize>,
    deadlines: &std::rc::Rc<super::super::desktop::DesktopWakeDeadlines>,
) -> (Win, super::super::frame_driver::FrameBinding) {
    let (win, frame) = install_window(rig, display, Some(Rc::clone(deadlines)));
    (win, frame.expect("a paced window has a frame binding"))
}

fn install_window(
    rig: &Rig,
    display: Option<usize>,
    deadlines: Option<Rc<super::super::desktop::DesktopWakeDeadlines>>,
) -> (Win, Option<super::super::frame_driver::FrameBinding>) {
    let host_window =
        with_owner_platform(|owner| owner.open_routed(flui_platform::WindowOptions::default()))
            .expect("an installed owner")
            .and_then(flui_native::WindowOpen::try_ready)
            .expect("headless windows are ready");
    let native = (&*host_window as &dyn std::any::Any)
        .downcast_ref::<HeadlessHostWindow>()
        .expect("headless window")
        .clone();
    let window: Rc<dyn PlatformWindow> = host_window;
    if let Some(index) = display {
        native.simulate_move_to(rig.ids[index]).expect("move");
    }
    let redraws = Arc::new(AtomicUsize::new(0));
    let fail_redraw = Arc::new(AtomicBool::new(false));
    let counter = Arc::clone(&redraws);
    let failing = Arc::clone(&fail_redraw);
    crate::app::runner::window_routes::WindowRoutes::of(&*window).route_frame_requested(
        move |_| {
            assert!(!failing.load(Ordering::SeqCst), "injected frame failure");
            counter.fetch_add(1, Ordering::SeqCst);
            flui_platform::FrameOutcome::Produced
        },
    );
    let runtime = build_ui_runtime(Rc::clone(&window), 1.0).expect("runtime");
    let mut installation = prepare_ui_runtime_alongside(runtime, Rc::clone(&window));
    let dispatcher = installation.dispatcher();
    installation.observe_window();
    let binding = deadlines.map(|deadlines| {
        installation
            .frame_driver(super::super::frame_driver::FrameDriver::TestDeadlines(
                deadlines,
            ))
            .expect("deadline driver")
            .binding
    });
    installation
        .submit()
        .outcome()
        .expect("an idle host publishes synchronously")
        .expect("installed");
    (
        Win {
            native,
            window,
            dispatcher,
            redraws,
            fail_redraw,
        },
        binding,
    )
}

impl Win {
    fn redraws(&self) -> usize {
        self.redraws.load(Ordering::SeqCst)
    }

    /// The display the presentation holds.
    fn display(&self) -> Option<WindowDisplay> {
        let id = self.dispatcher.address.presentation_id;
        let seen = Rc::new(RefCell::new(None));
        let out = Rc::clone(&seen);
        dispatch_platform_ui_runtime(
            self.dispatcher,
            RuntimeTask::TestCallback(Box::new(move |runtime| {
                *out.borrow_mut() = Some(runtime.window_display(id));
            })),
        )
        .expect("read the presentation");
        seen.borrow_mut().take().expect("read synchronously")
    }

    fn period_ms(&self) -> Option<u128> {
        self.display()
            .and_then(|display| display.refresh_period)
            .map(|period| period.get().as_millis())
    }
}

fn seed_holds_every_display_before_the_first_window() {
    let rig = boot();
    let accepted = Rig::accepted().expect("the host sampled at install");
    assert_eq!(accepted.displays().len(), 2, "no window is open yet");
    assert_eq!(
        accepted
            .get(rig.ids[LEFT])
            .and_then(|display| display.refresh_period)
            .map(flui_platform::RefreshPeriod::get),
        Some(Duration::from_millis(16))
    );
}

fn refresh_switch_publishes_a_new_snapshot() {
    let rig = boot();
    let before = Rig::accepted().expect("seed").revision();
    let win = open_test_window(&rig, None);
    assert_eq!(
        win.period_ms(),
        Some(16),
        "the seed carries the real period"
    );

    rig.period(LEFT, 8);
    rig.turns.drive();

    let after = Rig::accepted().expect("snapshot");
    assert_eq!(after.revision().get(), before.get() + 1);
    assert_eq!(
        win.period_ms(),
        Some(8),
        "the window follows its display's mode"
    );
}

fn a_change_racing_the_sample_still_reaches_the_window() {
    let rig = boot();
    let win = open_test_window(&rig, None);
    assert_eq!(win.period_ms(), Some(16));

    // The mode switches while the host is sampling: the sample it commits is the
    // old one, and the switch must still reach the window.
    let controls = rig.controls.clone();
    let left = rig.ids[LEFT];
    refresh_displays_with(move |owner| {
        let sampled = owner.display_snapshot();
        controls
            .simulate_display_change(
                left,
                DisplayChange::RefreshPeriod(Some(Duration::from_millis(7))),
            )
            .expect("change during the sample");
        sampled
    })
    .expect("sampling");
    assert_eq!(win.period_ms(), Some(16), "the committed sample was stale");

    rig.turns.drive();
    assert_eq!(
        win.period_ms(),
        Some(7),
        "the change that raced the sample was lost"
    );
}

fn snapshot_is_committed_before_observers_run() {
    let rig = boot();
    let win = open_test_window(&rig, None);
    let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let log = std::rc::Rc::clone(&seen);
    crate::app::runner::window_routes::WindowRoutes::of(&win.native).route_frame_requested(
        move |_| {
            let accepted =
                APP_RUNTIME.with(|slot| slot.borrow().installed_host.displays().snapshot());
            log.borrow_mut()
                .push(accepted.map(|snapshot| snapshot.revision().get()));
            flui_platform::FrameOutcome::Produced
        },
    );
    let before = Rig::accepted().expect("seed").revision().get();

    // One sample, taken directly: owner turns re-sample until they are idle, and
    // a later pass would hide what the first one did.
    rig.period(LEFT, 8);
    refresh_displays_with(flui_native::OwnerPlatform::display_snapshot).expect("sample");

    assert_eq!(
        *seen.borrow(),
        [Some(before + 1)],
        "the window observer ran before the host committed the snapshot"
    );
}

fn panicking_window_observer_keeps_the_snapshot_and_the_tail() {
    let rig = boot();
    let failing = open_test_window(&rig, None);
    let healthy = open_test_window(&rig, None);
    failing.fail_redraw.store(true, Ordering::SeqCst);
    let before = Rig::accepted().expect("seed").revision().get();

    rig.period(LEFT, 8);
    // The owner loop contains the failure; what is left to check is its effect.
    rig.turns.drive();

    assert_eq!(
        Rig::accepted().expect("snapshot").revision().get(),
        before + 1,
        "a failing window erased the accepted snapshot"
    );
    assert_eq!(
        healthy.period_ms(),
        Some(8),
        "a failing sibling cancelled the delivery of the others"
    );
}

/// A display change whose frame fails is still applied: the window answers
/// the failed frame `Failed`, nothing unwinds into the apply, and the next
/// change is delivered as usual.
fn a_failed_frame_keeps_the_applied_display() {
    let rig = boot();
    let win = open_test_window(&rig, None);
    win.fail_redraw.store(true, Ordering::SeqCst);

    rig.period(LEFT, 8);
    rig.turns.drive();
    assert_eq!(
        win.period_ms(),
        Some(8),
        "a failed frame undid the display it was asked for"
    );

    win.fail_redraw.store(false, Ordering::SeqCst);
    let before = win.redraws();
    rig.period(LEFT, 16);
    rig.turns.drive();
    assert_eq!(win.period_ms(), Some(16), "the next change was lost");
    assert!(win.redraws() > before, "the next change asked for no frame");
}

fn foreign_thread_invalidation_wakes_the_owner() {
    let rig = boot();
    let win = open_test_window(&rig, None);
    let owner_thread = std::thread::current().id();
    let ran_on = Rc::new(RefCell::new(Vec::new()));
    let log = Rc::clone(&ran_on);
    crate::app::runner::window_routes::WindowRoutes::of(&win.native).route_frame_requested(
        move |_| {
            log.borrow_mut().push(std::thread::current().id());
            flui_platform::FrameOutcome::Produced
        },
    );

    let controls = rig.controls.clone();
    let left = rig.ids[LEFT];
    std::thread::spawn(move || {
        controls
            .simulate_display_change(
                left,
                DisplayChange::RefreshPeriod(Some(Duration::from_millis(8))),
            )
            .expect("change from a foreign thread");
    })
    .join()
    .expect("foreign thread");
    assert!(
        ran_on.borrow().is_empty() && win.period_ms() == Some(16),
        "application code ran on the foreign thread"
    );

    rig.turns.drive();
    assert_eq!(
        win.period_ms(),
        Some(8),
        "the invalidation never woke the owner"
    );
    assert_eq!(*ran_on.borrow(), [owner_thread]);
}

fn moving_to_another_display_notifies_once() {
    let rig = boot();
    let win = open_test_window(&rig, None);
    let before = win.redraws();

    win.native.simulate_move_to(rig.ids[RIGHT]).expect("move");
    rig.turns.drive();

    assert_eq!(win.redraws(), before + 1, "one move is one notification");
    assert_eq!(
        win.display().map(|display| display.id),
        Some(rig.ids[RIGHT])
    );
    assert_eq!(win.period_ms(), None, "the right display reports no period");
}

fn refresh_change_of_own_display_notifies() {
    let rig = boot();
    let win = open_test_window(&rig, None);
    let before = win.redraws();

    rig.period(LEFT, 8);
    rig.turns.drive();

    assert_eq!(win.redraws(), before + 1);
}

fn other_displays_change_is_silent() {
    let rig = boot();
    let win = open_test_window(&rig, Some(LEFT));
    let before = win.redraws();

    rig.period(RIGHT, 8);
    rig.turns.drive();

    assert_eq!(
        win.redraws(),
        before,
        "a display the window is not on woke it"
    );
    assert_eq!(win.period_ms(), Some(16));
}

fn unread_field_change_is_silent() {
    let rig = boot();
    let win = open_test_window(&rig, None);
    let before = win.redraws();

    rig.controls
        .simulate_display_change(rig.ids[LEFT], DisplayChange::Name("renamed".into()))
        .expect("rename");
    rig.controls
        .simulate_display_change(
            rig.ids[LEFT],
            DisplayChange::ScaleFactor(
                flui_foundation::geometry::DevicePixelRatio::try_new(2.0)
                    .expect("a positive ratio"),
            ),
        )
        .expect("rescale");
    rig.turns.drive();

    assert_eq!(
        win.redraws(),
        before,
        "a field the window does not read woke it"
    );
}

fn several_changes_before_the_turn_deliver_the_last() {
    let rig = boot();
    let win = open_test_window(&rig, None);
    let before = win.redraws();

    rig.period(LEFT, 12);
    rig.period(LEFT, 10);
    rig.period(LEFT, 8);
    rig.turns.drive();

    assert_eq!(win.period_ms(), Some(8));
    assert_eq!(win.redraws(), before + 1, "three changes, one delivery");
}

fn new_secondary_window_starts_on_its_display() {
    let rig = boot();
    let _first = open_test_window(&rig, None);
    let second = open_test_window(&rig, Some(RIGHT));

    assert_eq!(
        second.display().map(|display| display.id),
        Some(rig.ids[RIGHT]),
        "the second window started on the primary display's default"
    );
}

fn window_opened_after_a_change_starts_with_the_new_period() {
    let rig = boot();
    rig.period(LEFT, 8);
    rig.turns.drive();

    let win = open_test_window(&rig, None);

    assert_eq!(
        win.period_ms(),
        Some(8),
        "the first frame would pace by the pre-change period"
    );
}

fn closed_window_receives_nothing() {
    let rig = boot();
    let win = open_test_window(&rig, None);
    let _other = open_test_window(&rig, None);
    let before = win.redraws();
    super::close_this_window(win.dispatcher);

    rig.period(LEFT, 8);
    rig.turns.drive();

    assert_eq!(win.redraws(), before, "a closed window was notified");
}

/// A renderer is set up for the colour profile the accepted snapshot gives
/// the window's display, and a profile change reaches the next one set up.
fn a_surface_is_set_up_for_the_colour_of_its_window_s_display() {
    use flui_platform::{CapabilityAbsence, ColorGamut, DisplayColor, Headroom};

    let rig = boot();
    let left = open_test_window(&rig, Some(LEFT));
    let right = open_test_window(&rig, Some(RIGHT));
    let colour_of = |win: &Win| super::super::host::display_color_of(win.window.as_ref());
    assert_eq!(
        colour_of(&left),
        Some(DisplayColor::Standard(ColorGamut::Srgb))
    );

    let hdr = DisplayColor::High(
        ColorGamut::Rec2020,
        Ok(Headroom::try_new(3.0).expect("headroom")),
    );
    rig.controls
        .simulate_display_change(rig.ids[LEFT], DisplayChange::Color(Ok(hdr)))
        .expect("HDR on");
    rig.controls
        .simulate_display_change(
            rig.ids[RIGHT],
            DisplayChange::Color(Err(CapabilityAbsence::NOT_ON_THIS_DEVICE)),
        )
        .expect("colour gone");
    rig.turns.drive();

    assert_eq!(
        colour_of(&left),
        Some(hdr),
        "the profile change was not accepted"
    );
    assert_eq!(
        left.display().and_then(|display| display.color),
        Some(hdr),
        "the window's presentation was not told its display changed colour"
    );
    assert_eq!(
        colour_of(&right),
        None,
        "a display without a colour leaves the surface's own report"
    );
}

#[test]
fn display_delivery_contract() {
    crate::table_test::run_table(
        "display_delivery_contract",
        &[
            (
                "seed_holds_every_display_before_the_first_window",
                seed_holds_every_display_before_the_first_window as fn(),
            ),
            (
                "refresh_switch_publishes_a_new_snapshot",
                refresh_switch_publishes_a_new_snapshot as fn(),
            ),
            (
                "a_change_racing_the_sample_still_reaches_the_window",
                a_change_racing_the_sample_still_reaches_the_window as fn(),
            ),
            (
                "snapshot_is_committed_before_observers_run",
                snapshot_is_committed_before_observers_run as fn(),
            ),
            (
                "panicking_window_observer_keeps_the_snapshot_and_the_tail",
                panicking_window_observer_keeps_the_snapshot_and_the_tail as fn(),
            ),
            (
                "a_failed_frame_keeps_the_applied_display",
                a_failed_frame_keeps_the_applied_display as fn(),
            ),
            (
                "foreign_thread_invalidation_wakes_the_owner",
                foreign_thread_invalidation_wakes_the_owner as fn(),
            ),
            (
                "a_surface_is_set_up_for_the_colour_of_its_window_s_display",
                a_surface_is_set_up_for_the_colour_of_its_window_s_display as fn(),
            ),
        ],
    );
}

#[test]
fn window_display_observation_contract() {
    crate::table_test::run_table(
        "window_display_observation_contract",
        &[
            (
                "moving_to_another_display_notifies_once",
                moving_to_another_display_notifies_once as fn(),
            ),
            (
                "refresh_change_of_own_display_notifies",
                refresh_change_of_own_display_notifies as fn(),
            ),
            (
                "other_displays_change_is_silent",
                other_displays_change_is_silent as fn(),
            ),
            (
                "unread_field_change_is_silent",
                unread_field_change_is_silent as fn(),
            ),
            (
                "several_changes_before_the_turn_deliver_the_last",
                several_changes_before_the_turn_deliver_the_last as fn(),
            ),
            (
                "new_secondary_window_starts_on_its_display",
                new_secondary_window_starts_on_its_display as fn(),
            ),
            (
                "window_opened_after_a_change_starts_with_the_new_period",
                window_opened_after_a_change_starts_with_the_new_period as fn(),
            ),
            (
                "closed_window_receives_nothing",
                closed_window_receives_nothing as fn(),
            ),
        ],
    );
}

fn wake_deadlines() -> std::rc::Rc<super::super::desktop::DesktopWakeDeadlines> {
    std::rc::Rc::new(super::super::desktop::DesktopWakeDeadlines {
        fallback: std::rc::Rc::new(super::super::frame_pacing::FallbackWake::new()),
        first_reveal: std::rc::Rc::new(super::super::first_reveal::FirstReveal::new()),
    })
}

/// 0.95 of a period, the fraction the fallback waits (ADR-0353).
fn deferral(period: Duration) -> Duration {
    period.mul_f64(0.95)
}

/// What the host's wake-deadline query reports across every installed window.
fn frame_deadline() -> Option<web_time::Instant> {
    APP_RUNTIME.with(|slot| {
        let state = slot.borrow();
        state
            .installed_host
            .native()
            .frame_deadline(state.installed_host.logical())
    })
}

/// How far ahead of now the window's pacing deadline sits after a frame that
/// presented nothing: the frame is delivered to the window's driver, which arms
/// the fallback from the presentation's refresh interval, and the deadline is
/// read back through the host's wake-deadline query. The smallest of several
/// frames, because a slow host can only lengthen the gap.
fn armed_gap(win: &Win, frame: super::super::frame_driver::FrameBinding) -> Duration {
    armed_gap_read(win, frame, frame_deadline)
}

/// [`armed_gap`] with the deadline read by `deadline`: the host's query
/// reports the earliest deadline of every window, so a row with two paced
/// windows reads the one it measures from that window's own fallback.
fn armed_gap_read(
    win: &Win,
    frame: super::super::frame_driver::FrameBinding,
    deadline: impl Fn() -> Option<web_time::Instant>,
) -> Duration {
    (0..5)
        .map(|_| {
            let before = web_time::Instant::now();
            dispatch_platform_ui_runtime(
                win.dispatcher,
                RuntimeTask::Frame(frame, flui_native::frame_request_now()),
            )
            .expect("deliver a frame");
            deadline()
                .expect("the frame armed the fallback")
                .saturating_duration_since(before)
        })
        .min()
        .expect("five frames")
}

/// The gap is the deferral plus however long the host took; this is how much
/// slack a healthy run is allowed, far below the difference between the
/// periods these rows tell apart.
const SLACK: Duration = Duration::from_millis(5);

fn assert_paced_by(gap: Duration, period: Duration, what: &str) {
    let expected = deferral(period);
    assert!(
        gap >= expected && gap < expected + SLACK,
        "{what}: expected about {expected:?}, got {gap:?}"
    );
}

fn fallback_wake_follows_a_refresh_change_without_resize() {
    let rig = boot();
    let deadlines = wake_deadlines();
    let (win, frame) = open_paced_window(&rig, None, &deadlines);
    assert_paced_by(
        armed_gap(&win, frame),
        Duration::from_millis(16),
        "at install",
    );

    // The display switches mode; the window is not resized or moved.
    rig.period(LEFT, 8);
    rig.turns.drive();

    assert_paced_by(
        armed_gap(&win, frame),
        Duration::from_millis(8),
        "after the mode switch (the fallback kept the period it had at install)",
    );
}

fn fallback_wake_returns_to_60_hz_when_the_period_becomes_unknown() {
    let rig = boot();
    let deadlines = wake_deadlines();
    let (win, frame) = open_paced_window(&rig, None, &deadlines);
    rig.period(LEFT, 8);
    rig.turns.drive();
    assert_paced_by(
        armed_gap(&win, frame),
        Duration::from_millis(8),
        "on the 8 ms display",
    );

    // The window moves to a display that reports nothing.
    win.native.simulate_move_to(rig.ids[RIGHT]).expect("move");
    rig.turns.drive();

    assert_paced_by(
        armed_gap(&win, frame),
        flui_runtime::ui_runtime::DEFAULT_REFRESH_PERIOD,
        "on a display with no period (the fallback held the previous display's)",
    );
}

fn secondary_window_paces_by_its_own_display() {
    let rig = boot();
    rig.period(RIGHT, 8);
    rig.turns.drive();
    let (main_deadlines, secondary_deadlines) = (wake_deadlines(), wake_deadlines());
    let (main, main_frame) = open_paced_window(&rig, Some(LEFT), &main_deadlines);
    let (secondary, secondary_frame) = open_paced_window(&rig, Some(RIGHT), &secondary_deadlines);

    assert_paced_by(
        armed_gap(&main, main_frame),
        Duration::from_millis(16),
        "the main window",
    );
    // Read from the secondary's own fallback: the host's query reports the
    // earliest deadline of any window, and the main window's, armed above,
    // becomes the earliest once the host has spent half a period since.
    let own_deadline = || {
        secondary_deadlines
            .fallback
            .next_wake(web_time::Instant::now(), Duration::from_millis(8))
    };
    assert_paced_by(
        armed_gap_read(&secondary, secondary_frame, own_deadline),
        Duration::from_millis(8),
        "the secondary window (paced by the main window's display)",
    );
}

fn a_deadline_unanswered_for_ten_ms_is_abandoned_after_a_move_to_an_8_ms_display() {
    let rig = boot();
    rig.period(RIGHT, 8);
    rig.turns.drive();
    let deadlines = wake_deadlines();
    let (win, frame) = open_paced_window(&rig, Some(LEFT), &deadlines);
    dispatch_platform_ui_runtime(
        win.dispatcher,
        RuntimeTask::Frame(frame, flui_native::frame_request_now()),
    )
    .expect("frame");
    let deadline = frame_deadline().expect("armed on the 16 ms display");

    // Let the deadline pass by 10 ms; the loop looks at it then, which reports
    // it due (the first report starts the period the platform has to answer).
    let wait =
        (deadline + Duration::from_millis(10)).saturating_duration_since(web_time::Instant::now());
    hold_for(wait);
    let late = web_time::Instant::now().saturating_duration_since(deadline);
    let reported = frame_deadline();
    if late < Duration::from_millis(16) {
        assert!(
            reported.is_some(),
            "{late:?} late on a 16 ms display is still a wake to answer"
        );
    }

    // The report goes unanswered for another 10 ms, then the window moves.
    hold_for(Duration::from_millis(10));
    win.native.simulate_move_to(rig.ids[RIGHT]).expect("move");
    rig.turns.drive();

    assert_eq!(
        frame_deadline(),
        None,
        "10 ms unanswered on an 8 ms display is a wake that is not coming"
    );
}

/// A window that is to be shown without its first picture is asked for the
/// frame that shows it once, as that is due: while its frames do not come, the
/// wakes that follow are other windows', each of which would ask for it again.
///
/// Red-check: answer a driver's deadline with no word of its runtime's.
/// ```diff
/// src/app/runner/frame_driver.rs
/// -                (logical
/// -                    .frame_due_for(record.binding.0.ui_runtime_id, at)
/// -                    .ok())
/// -                .flatten()
/// +                Some(at)
/// ```
fn a_reveal_whose_frame_does_not_come_is_asked_for_once() {
    let rig = boot();
    let deadlines = wake_deadlines();
    let (win, _frame) = open_paced_window(&rig, None, &deadlines);
    let first_frame = web_time::Instant::now()
        .checked_sub(super::super::first_reveal::FirstReveal::FALLBACK)
        .expect("the clock is past a second");
    assert!(!deadlines.first_reveal.after_frame(false, first_frame));
    dispatch_platform_ui_runtime(
        win.dispatcher,
        RuntimeTask::TestCallback(Box::new(|runtime| {
            runtime.scheduler().withhold_frames();
        })),
    )
    .expect("an idle installed runtime");
    let due = frame_deadline().expect("the reveal is due");
    assert!(due <= web_time::Instant::now());
    assert_eq!(frame_deadline(), None);
}

#[test]
fn display_pacing_contract() {
    crate::table_test::run_table(
        "display_pacing_contract",
        &[
            (
                "fallback_wake_follows_a_refresh_change_without_resize",
                fallback_wake_follows_a_refresh_change_without_resize as fn(),
            ),
            (
                "fallback_wake_returns_to_60_hz_when_the_period_becomes_unknown",
                fallback_wake_returns_to_60_hz_when_the_period_becomes_unknown as fn(),
            ),
            (
                "a_reveal_whose_frame_does_not_come_is_asked_for_once",
                a_reveal_whose_frame_does_not_come_is_asked_for_once as fn(),
            ),
            (
                "secondary_window_paces_by_its_own_display",
                secondary_window_paces_by_its_own_display as fn(),
            ),
            (
                "a_deadline_unanswered_for_ten_ms_is_abandoned_after_a_move_to_an_8_ms_display",
                a_deadline_unanswered_for_ten_ms_is_abandoned_after_a_move_to_an_8_ms_display
                    as fn(),
            ),
        ],
    );
}

/// The runtime's demand for the display's highest rate reaches the window the
/// presentation follows, and a native surface that replaces the one it rode on
/// gets the request again.
fn hint_is_reapplied_when_the_native_window_is_replaced_after_resume() {
    use flui_platform::FrameRateHint::{Default, High};
    use flui_runtime::frame_rate_demand::FrameRateDemand;

    let rig = boot();
    let win = open_test_window(&rig, Some(LEFT));
    let host = APP_RUNTIME.with(|slot| slot.borrow().installed_host.clone());
    assert_eq!(win.native.frame_rate_hints(), [], "nothing asked yet");

    host.effects()
        .frame_rate_demand_changed(win.dispatcher.address, FrameRateDemand::Active);
    assert_eq!(win.native.frame_rate_hints(), [High]);

    // Resume replaced the native window: the request that rode on the old one
    // is gone, and the host sends the current one again.
    let _ = dispatch_platform_ui_runtime(
        win.dispatcher,
        RuntimeTask::Event(RuntimeEvent::SurfaceRestored),
    );
    assert_eq!(win.native.frame_rate_hints(), [High, High]);

    host.effects()
        .frame_rate_demand_changed(win.dispatcher.address, FrameRateDemand::Idle);
    let _ = dispatch_platform_ui_runtime(
        win.dispatcher,
        RuntimeTask::Event(RuntimeEvent::SurfaceRestored),
    );
    assert_eq!(
        win.native.frame_rate_hints(),
        [High, High, Default, Default],
        "a released demand is what a replaced window is told, not the last raised one"
    );
}

#[test]
fn frame_rate_hint_contract() {
    crate::table_test::run_table(
        "frame_rate_hint_contract",
        &[(
            "hint_is_reapplied_when_the_native_window_is_replaced_after_resume",
            hint_is_reapplied_when_the_native_window_is_replaced_after_resume as fn(),
        )],
    );
}
