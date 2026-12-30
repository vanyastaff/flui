//! A headless window's frame request runs the frame callback on the owner
//! thread, whichever thread asks: `PlatformWindow::request_redraw` is called
//! from async wakers, and the callback is owner code. So is the application's
//! owner-turn callback, which a worker's wake runs on the owner.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::thread::{self, ThreadId};

use flui_foundation::sync::CrossThreadMutex;
use flui_native::testing::{HeadlessHostWindow, HeadlessOwnerTurns, HeadlessPlatform};
use flui_native::{HostWindow, OwnerPlatform, Platform as _};
use flui_platform::{EventTime, FramePresented, WindowOptions};
use flui_testing::window_conformance::fixture_frame as frame;
use flui_testing::window_handler::{HandlerCall, RecordingWindowHandler};

struct Session {
    owner: OwnerPlatform,
    turns: HeadlessOwnerTurns,
}

fn session() -> Session {
    let platform = HeadlessPlatform::new();
    let turns = platform.owner_turns();
    let saved = std::rc::Rc::new(std::cell::RefCell::new(None));
    let installed = std::rc::Rc::clone(&saved);
    Box::new(platform)
        .run(crate::app::on_ready(move |owner| {
            *installed.borrow_mut() = Some(owner);
            Ok(())
        }))
        .expect("headless owner");
    let owner = saved.borrow_mut().take().expect("started owner");
    Session { owner, turns }
}

impl Session {
    /// A window, and the threads its handler's `frame_requested` ran on.
    fn open(&self) -> (Rc<dyn HostWindow>, Arc<CrossThreadMutex<Vec<ThreadId>>>) {
        let handler = RecordingWindowHandler::new();
        let log = Arc::new(CrossThreadMutex::new(Vec::new()));
        let sink = Arc::clone(&log);
        handler.react_to_frame(move |_| sink.lock().push(thread::current().id()));
        let window = self
            .owner
            .open_window(WindowOptions::default(), handler)
            .expect("open")
            .try_ready()
            .expect("ready");
        (window, log)
    }
}

fn a_redraw_requested_off_the_owner_runs_in_the_owners_next_turn() {
    let session = session();
    let (window, frames) = session.open();

    let requester = window.redraw_requester();
    thread::spawn(move || {
        requester.request_redraw();
        requester.request_redraw();
    })
    .join()
    .expect("requesting thread");
    assert!(
        frames.lock().is_empty(),
        "the requesting thread runs no owner callback"
    );

    session.turns.drive();
    assert_eq!(
        *frames.lock(),
        [thread::current().id()],
        "one coalesced frame, on the owner"
    );
}

fn a_redraw_requested_on_the_owner_dispatches_at_once() {
    let session = session();
    let (window, frames) = session.open();

    window.request_redraw();
    assert_eq!(*frames.lock(), [thread::current().id()]);
}

/// A window that nobody sees is given no frame, as no window system gives it one, and the
/// frame it asked for meanwhile, once, as it is seen again.
/// Red-check: forget that it asked, and what changed unseen is not drawn.
/// ```diff
/// src/owner/headless.rs
/// -self.owed.set(true);
/// +self.owed.set(self.paced);
/// ```
fn a_covered_windows_frame_comes_as_it_is_seen_again() {
    let session = session();
    let (window, frames) = session.open();
    let headless = (&*window as &dyn std::any::Any)
        .downcast_ref::<HeadlessHostWindow>()
        .expect("a headless window");
    let count = || frames.lock().len();
    headless.simulate_occlusion(true);
    let before = count();
    window.request_redraw();
    window.request_redraw();
    session.turns.drive();
    assert_eq!(count(), before, "nobody sees it");
    headless.simulate_occlusion(false);
    session.turns.drive();
    assert_eq!(count(), before + 1);
    headless.simulate_occlusion(true);
    headless.simulate_occlusion(false);
    session.turns.drive();
    assert_eq!(count(), before + 1, "it asked for none");
}

/// A window with paced frames has one frame at each refresh of the screen however often it
/// asked, stamped with the refresh's time; one it asks for from inside a frame, as an animated
/// window does, waits for the next, and one asked for while nobody saw the window waits for a
/// refresh that shows it.
/// Red-check: leave the request owed as its frame runs, and the window is drawn at every refresh
/// for ever; give it as it is asked, and an animated window never lets the owner's turn end.
/// ```diff
/// src/owner/headless.rs
/// -&& self.owed.replace(false)
/// +&& self.owed.get()
/// ```
/// ```diff
/// src/owner/headless.rs
/// -if self.withheld.get() || self.paced {
/// +if self.withheld.get() {
/// ```
fn a_paced_window_has_one_frame_at_each_refresh() {
    let platform = HeadlessPlatform::new().with_paced_frames();
    let (screen, turns) = (platform.open_windows(), platform.owner_turns());
    let opened = crate::Opened::on(&platform, WindowOptions::default()).expect("open");
    let window = Rc::clone(&opened.window);
    let animated = Rc::new(Cell::new(false));
    let runs_on = Rc::clone(&animated);
    opened.handler.react_to_frame(move |_| {
        if runs_on.get() {
            window.request_redraw();
        }
    });
    // Settle what the opening asked for.
    screen.refresh(EventTime::from_nanos(0));
    let shown_at = |vsync: u64| {
        opened.handler.take_calls();
        screen.refresh(EventTime::from_nanos(vsync));
        turns.drive();
        opened
            .handler
            .take_calls()
            .into_iter()
            .filter_map(|call| match call {
                HandlerCall::FrameRequested(request) => Some(request.vsync),
                _ => None,
            })
            .collect::<Vec<_>>()
    };

    assert_eq!(shown_at(1), [], "it asked for none");
    opened.window.request_redraw();
    opened.window.request_redraw();
    assert_eq!(shown_at(2), [EventTime::from_nanos(2)]);
    assert_eq!(shown_at(3), []);

    animated.set(true);
    opened.window.request_redraw();
    assert_eq!(shown_at(4), [EventTime::from_nanos(4)]);
    animated.set(false);
    assert_eq!(shown_at(5), [EventTime::from_nanos(5)]);

    headless(&opened).simulate_occlusion(true);
    opened.window.request_redraw();
    assert_eq!(shown_at(6), [], "nobody sees it");
    headless(&opened).simulate_occlusion(false);
    turns.drive();
    assert_eq!(shown_at(7), [EventTime::from_nanos(7)]);
}

/// A headless platform whose windows report presentation.
fn reporting_platform() -> HeadlessPlatform {
    HeadlessPlatform::new().with_window_capabilities(flui_platform::WindowCapabilities::ALL)
}

/// A window of `platform`.
fn reporting_window(platform: &HeadlessPlatform) -> crate::Opened {
    crate::Opened::on(platform, WindowOptions::default()).expect("open")
}

/// The headless window behind `opened`.
fn headless(opened: &crate::Opened) -> &HeadlessHostWindow {
    (&*opened.window as &dyn std::any::Any)
        .downcast_ref::<HeadlessHostWindow>()
        .expect("the headless platform opens headless windows")
}

/// Present `epoch` into the window's surface, as the raster side does.
fn present(opened: &crate::Opened, epoch: u64) {
    opened
        .window
        .surface_target()
        .pre_present_notify(Some(frame(epoch)), flui_platform::SwapChainStatistics::None);
}

/// What the window's next frame request carries.
fn next_request_carries(opened: &crate::Opened) -> Vec<Option<FramePresented>> {
    opened.handler.take_calls();
    opened.window.request_redraw();
    opened
        .handler
        .take_calls()
        .into_iter()
        .filter_map(|call| match call {
            HandlerCall::FrameRequested(request) => Some(request.presented),
            _ => None,
        })
        .collect()
}

/// A report names the present it describes, not the newest one made: with two
/// presents in flight the window system shows the first, the request carries
/// the first frame, and a present the window system discarded is never
/// reported.
fn a_presentation_report_names_the_present_it_describes() {
    let platform = reporting_platform();
    let opened = reporting_window(&platform);
    let window = headless(&opened);
    present(&opened, 1);
    present(&opened, 2);
    let at = EventTime::now();
    assert_eq!(window.simulate_presented(at, None), Some(frame(1)));
    assert_eq!(
        next_request_carries(&opened),
        [Some(FramePresented::new(frame(1), at))],
        "two presents in flight: the first is shown"
    );

    present(&opened, 3);
    assert_eq!(window.simulate_discarded(), Some(frame(2)));
    let later = EventTime::now();
    assert_eq!(window.simulate_presented(later, None), Some(frame(3)));
    assert_eq!(
        next_request_carries(&opened),
        [Some(FramePresented::new(frame(3), later))],
        "the discarded present is skipped"
    );
    assert_eq!(window.simulate_presented(EventTime::now(), None), None);
    assert_eq!(next_request_carries(&opened), [None], "nothing waits");
}

/// A window system that stamps one presentation an hour ahead (a stamp left
/// on its own clock's epoch) costs the window that report alone: the frame
/// shown after it is still reported by the window's next request.
fn a_presentation_stamped_far_ahead_does_not_silence_the_reports_after_it() {
    let platform = reporting_platform();
    let opened = reporting_window(&platform);
    let window = headless(&opened);
    present(&opened, 1);
    present(&opened, 2);

    let hour = std::time::Duration::from_secs(3600);
    window.simulate_presented(EventTime::now() + hour, None);
    let at = EventTime::now();
    window.simulate_presented(at, None);
    assert_eq!(
        next_request_carries(&opened),
        [Some(FramePresented::new(frame(2), at))],
        "the request carries the frame shown after the wrong stamp"
    );
}

/// A window system whose every stamp leads the event clock by two refreshes
/// (a compositor that adds its display's latency) still has each frame
/// request carry a report, with the stamp the window system gave.
fn a_window_whose_stamps_lead_the_clock_reports_on_every_request() {
    let platform = reporting_platform();
    let opened = reporting_window(&platform);
    let window = headless(&opened);
    let lead = std::time::Duration::from_millis(33);

    for epoch in 1..=4 {
        present(&opened, epoch);
        let stamp = EventTime::now() + lead;
        window.simulate_presented(stamp, None);
        assert_eq!(
            next_request_carries(&opened),
            [Some(FramePresented::new(frame(epoch), stamp))],
            "frame {epoch}"
        );
    }
}

/// The application's owner-turn callback is owner code too: it keeps
/// owner-local state (`Rc`, `Cell`) the turn a worker's wake posts reads,
/// and the platform's quit drops it on the owner thread.
fn an_owner_turn_callback_keeps_owner_local_state_until_the_quit() {
    struct Captured(Rc<Cell<bool>>);
    impl Drop for Captured {
        fn drop(&mut self) {
            self.0.set(true);
        }
    }

    let session = session();
    let runs = Rc::new(Cell::new(0_usize));
    let dropped = Rc::new(Cell::new(false));
    let counted = Rc::clone(&runs);
    let captured = Captured(Rc::clone(&dropped));
    session.owner.on_wake(Box::new(move || {
        let _held = &captured;
        counted.set(counted.get() + 1);
    }));

    let proxy = session.owner.proxy();
    thread::spawn(move || proxy.wake().expect("a worker wakes the owner"))
        .join()
        .expect("waking thread");
    assert_eq!(runs.get(), 0, "the waking thread runs no owner callback");
    session.turns.drive();
    assert_eq!(runs.get(), 1, "the owner's turn runs the callback");
    assert!(!dropped.get(), "a turn keeps the callback for the next one");

    session.owner.quit();
    assert!(
        dropped.get(),
        "the quit drops the callback and its captures on the owner"
    );
}

/// A callback offered once the owner stopped accepting work is dropped on
/// the spot, captures included, under containment, and no later turn runs
/// it: no turn comes.
fn an_owner_turn_callback_offered_after_the_quit_is_dropped_unrun() {
    let session = session();
    session.owner.quit();
    session.turns.drive();

    let ledger = flui_testing::drop_ledger::DropLedger::new();
    let sentinel = ledger.plant();
    let runs = Rc::new(Cell::new(0_usize));
    let counted = Rc::clone(&runs);
    session.owner.on_wake(Box::new(move || {
        let _held = &sentinel;
        counted.set(counted.get() + 1);
    }));
    assert_eq!(ledger.live(), 0, "the refused callback is dropped at once");

    assert!(
        session.owner.proxy().wake().is_err(),
        "the stopped owner takes no wake"
    );
    session.turns.drive();
    assert_eq!(runs.get(), 0, "no turn runs the refused callback");

    // A refused callback whose capture panics in its drop is contained:
    // `on_wake` returns, and the next refusal drops its callback the same way.
    struct PanicsOnDrop;
    impl Drop for PanicsOnDrop {
        fn drop(&mut self) {
            panic!("a refused callback's capture panicked in its drop");
        }
    }
    let panics = PanicsOnDrop;
    session.owner.on_wake(Box::new(move || {
        let _held = &panics;
    }));
    let after = ledger.plant();
    session.owner.on_wake(Box::new(move || {
        let _held = &after;
    }));
    assert_eq!(
        ledger.live(),
        0,
        "a refusal after a contained panic still drops"
    );
}
#[test]
fn headless_redraw_contracts() {
    super::run_table(
        "headless_redraw",
        &[
            (
                "a_redraw_requested_off_the_owner_runs_in_the_owners_next_turn",
                a_redraw_requested_off_the_owner_runs_in_the_owners_next_turn,
            ),
            (
                "a_redraw_requested_on_the_owner_dispatches_at_once",
                a_redraw_requested_on_the_owner_dispatches_at_once,
            ),
            (
                "a_covered_windows_frame_comes_as_it_is_seen_again",
                a_covered_windows_frame_comes_as_it_is_seen_again,
            ),
            (
                "a_paced_window_has_one_frame_at_each_refresh",
                a_paced_window_has_one_frame_at_each_refresh,
            ),
            (
                "a_presentation_report_names_the_present_it_describes",
                a_presentation_report_names_the_present_it_describes,
            ),
            (
                "a_presentation_stamped_far_ahead_does_not_silence_the_reports_after_it",
                a_presentation_stamped_far_ahead_does_not_silence_the_reports_after_it,
            ),
            (
                "a_window_whose_stamps_lead_the_clock_reports_on_every_request",
                a_window_whose_stamps_lead_the_clock_reports_on_every_request,
            ),
            (
                "an_owner_turn_callback_keeps_owner_local_state_until_the_quit",
                an_owner_turn_callback_keeps_owner_local_state_until_the_quit,
            ),
            (
                "an_owner_turn_callback_offered_after_the_quit_is_dropped_unrun",
                an_owner_turn_callback_offered_after_the_quit_is_dropped_unrun,
            ),
        ],
    );
}
