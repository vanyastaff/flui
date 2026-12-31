//! When the X server shows a window's frame, on a real server: a client of the
//! test's own presents pixmaps to the window through the Present extension, as
//! a GPU driver's swap chain does, and the window's next frame request carries
//! what the server says of them. A software Vulkan driver puts its images on
//! an Xvfb without the extension, so no renderer here completes a present.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::{Duration, Instant};

use flui_foundation::{FrameLatency, FrameStamp, PresentedMode};
use flui_native::testing::app::with_log;
use flui_native::testing::x11::run_for;
use flui_native::{HostWindow, Platform as _, PlatformProxy, X11Platform};
use flui_platform::{
    CapabilityAbsence, EventTime, FramePresented, NewSwapChain, SettledFrames, SwapChainStatistics,
    WindowCapability, WindowCommand, WindowOptions,
};
use flui_testing::window_commands::AdmitAndApply as _;
use flui_testing::window_conformance::fixture_frame;
use flui_testing::window_handler::RecordingWindowHandler;
use raw_window_handle::{HasDisplayHandle as _, RawDisplayHandle};
use x11rb::connection::Connection as _;
use x11rb::protocol::Event;
use x11rb::protocol::present::{self, ConnectionExt as _};
use x11rb::protocol::xproto::{ConfigureWindowAux, ConnectionExt as _, Pixmap, WindowClass};
use x11rb::rust_connection::RustConnection;
use x11rb::xcb_ffi::XCBConnection;

use crate::cases::{
    X11Fixture, atom, counter_reader, counter_value, resize_counters, send_sync_request,
    turn_until, xid_of,
};

pub(crate) const CASES: &[(&str, fn())] = &[
    (
        "a_present_the_server_shows_reports_its_frame",
        a_present_the_server_shows_reports_its_frame,
    ),
    (
        "a_driver_that_numbers_presents_its_own_way_reports_none",
        a_driver_that_numbers_presents_its_own_way_reports_none,
    ),
    (
        "a_frame_of_a_window_not_on_the_screen_is_not_reported",
        a_frame_of_a_window_not_on_the_screen_is_not_reported,
    ),
    (
        "a_resize_is_answered_once_its_frame_is_shown",
        a_resize_is_answered_once_its_frame_is_shown,
    ),
    (
        "a_resize_waits_past_the_frames_from_before_it",
        a_resize_waits_past_the_frames_from_before_it,
    ),
    (
        "a_window_nobody_completes_presents_of_animates_at_its_display_rate",
        a_window_nobody_completes_presents_of_animates_at_its_display_rate,
    ),
    (
        "a_driver_takes_no_event_of_the_window",
        a_driver_takes_no_event_of_the_window,
    ),
    (
        "a_frame_starts_once_the_swap_chain_has_room_for_it",
        a_frame_starts_once_the_swap_chain_has_room_for_it,
    ),
    (
        "a_moving_deadline_sleeps_while_a_frame_waits_for_its_chain",
        a_moving_deadline_sleeps_while_a_frame_waits_for_its_chain,
    ),
];

/// A GPU driver's part in a present: its own connection, and an image the
/// size of nothing in particular.
pub(crate) struct StandInDriver {
    server: RustConnection,
    window: u32,
    image: Pixmap,
    /// The presents made that the server has not completed.
    in_flight: Cell<u32>,
}

impl StandInDriver {
    /// The driver of the window `window`.
    pub(crate) fn new(window: u32) -> Self {
        let (server, screen) = RustConnection::connect(None).expect("the X server answers");
        server
            .present_query_version(1, 0)
            .expect("request")
            .reply()
            .expect("the server has the Present extension");
        let image = server.generate_id().expect("an id");
        let depth = server.setup().roots[screen].root_depth;
        server
            .create_pixmap(depth, image, window, 16, 16)
            .expect("request");
        let heard = server.generate_id().expect("an id");
        server
            .present_select_input(heard, window, present::EventMask::COMPLETE_NOTIFY)
            .expect("request")
            .check()
            .expect("the driver hears its completions");
        Self {
            server,
            window,
            image,
            in_flight: Cell::new(0),
        }
    }

    /// Wait until the server has completed every present made, whatever else
    /// the machine does meanwhile. The window hears of each as the driver does.
    pub(crate) fn settle(&self) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while self.in_flight.get() > 0 {
            match self.server.poll_for_event().expect("the server answers") {
                Some(Event::PresentCompleteNotify(_)) => {
                    self.in_flight.set(self.in_flight.get() - 1);
                }
                Some(_) => {}
                None => {
                    assert!(Instant::now() < deadline, "a present is not completed");
                    std::thread::sleep(Duration::from_millis(1));
                }
            }
        }
    }

    /// Present the image at the next refresh, as present `serial`.
    pub(crate) fn present(&self, serial: u32) {
        self.in_flight.set(self.in_flight.get() + 1);
        self.server
            .present_pixmap(
                self.window,
                self.image,
                serial,
                x11rb::NONE,
                x11rb::NONE,
                0,
                0,
                x11rb::NONE,
                x11rb::NONE,
                x11rb::NONE,
                u32::from(present::Option::NONE),
                0,
                0,
                0,
                &[],
            )
            .expect("request")
            .check()
            .expect("the server takes the present");
    }
}

/// The reports the frame requests of a window carried, in order.
#[derive(Clone, Default)]
struct Reports(Rc<RefCell<Vec<FramePresented>>>);

impl Reports {
    /// The epoch of each reported frame.
    fn frames(&self) -> Vec<u64> {
        self.0
            .borrow()
            .iter()
            .map(|report| report.frame.epoch.get())
            .collect()
    }
}

/// A window whose handler keeps the reports its frame requests carry.
fn reporting(title: &str) -> (X11Fixture, Reports) {
    let handler = RecordingWindowHandler::new();
    let reports = Reports::default();
    handler.react_to_frame({
        let reports = reports.clone();
        move |request| reports.0.borrow_mut().extend(request.presented)
    });
    (X11Fixture::open_with(title, handler), reports)
}

fn reports_presentation(window: &dyn HostWindow) -> WindowCapability {
    window.state().capabilities.reports_presentation()
}

/// A frame the server shows is reported by the next frame request, named by
/// the frame its present carried and stamped between its hand-over and the
/// request; a swap chain that replaces another numbers its presents from 1
/// again and is still told apart. A window says it reports from the first
/// completion on, and so does each window of the platform, one opened later
/// too; once a compositing manager runs, the report is the emulated one.
fn a_present_the_server_shows_reports_its_frame() {
    let (fixture, reports) = reporting("presented");
    let driver = StandInDriver::new(fixture.xid);
    let target = fixture.window.surface_target();
    assert_eq!(
        reports_presentation(fixture.window.as_ref()),
        WindowCapability::Absent(CapabilityAbsence::NOT_ON_THIS_DEVICE),
        "no present completed yet"
    );

    // Two presents of one swap chain, then two of the one that replaced it.
    for (made, epoch) in [(0, 1), (1, 2), (0, 3), (1, 4)] {
        let before = EventTime::now();
        target.pre_present_notify(
            Some(fixture_frame(epoch)),
            SwapChainStatistics::Presents(made),
        );
        driver.present(u32::try_from(made + 1).expect("a small number"));
        turn_until(&fixture, "the report", || {
            fixture.window.request_redraw();
            reports.frames().last() == Some(&epoch)
        });
        let at = reports.0.borrow().last().expect("a report").at;
        assert!(
            before <= at && at <= EventTime::now(),
            "frame {epoch}, presented after {before:?}, was shown at {at:?}"
        );
    }
    assert_eq!(reports.frames(), [1, 2, 3, 4], "each frame once");

    assert_eq!(
        reports_presentation(fixture.window.as_ref()),
        WindowCapability::Native
    );
    let later = fixture
        .platform
        .open_window(WindowOptions::default(), RecordingWindowHandler::new())
        .expect("an X11 window opens");
    assert_eq!(
        reports_presentation(later.as_ref()),
        WindowCapability::Native,
        "the driver is the platform's"
    );
    later.close_for_cleanup();

    // A stand-in compositing manager: a client that owns the selection.
    let selection = atom(&driver.server, "_NET_WM_CM_S0");
    let owner = driver.server.generate_id().expect("an id");
    driver
        .server
        .create_window(
            x11rb::COPY_DEPTH_FROM_PARENT,
            owner,
            fixture.root(),
            0,
            0,
            1,
            1,
            0,
            WindowClass::INPUT_ONLY,
            x11rb::COPY_FROM_PARENT,
            &x11rb::protocol::xproto::CreateWindowAux::new(),
        )
        .expect("request");
    driver
        .server
        .set_selection_owner(owner, selection, x11rb::CURRENT_TIME)
        .expect("request")
        .check()
        .expect("the selection is taken");
    turn_until(&fixture, "the compositing manager", || {
        reports_presentation(fixture.window.as_ref()) == WindowCapability::Emulated
    });
}

/// A driver that numbers its presents its own way names no frame: the window
/// reports none from the completion that shows it on, nor says it would,
/// whatever number a later present has. One whose first number is another than 1
/// is found out by its first present, one that counts on across swap chains by
/// the first present of the second.
fn a_driver_that_numbers_presents_its_own_way_reports_none() {
    struct Driver {
        numbers: &'static str,
        /// The count of the swap chain and the driver's number of each present.
        presents: &'static [(u64, u32)],
        reported: &'static [u64],
    }
    let drivers = [
        Driver {
            numbers: "from seven",
            presents: &[(0, 7), (1, 1), (2, 2), (3, 3)],
            reported: &[],
        },
        Driver {
            numbers: "across swap chains",
            presents: &[(0, 1), (0, 2), (1, 3), (2, 1)],
            reported: &[1],
        },
    ];
    for Driver {
        numbers,
        presents,
        reported,
    } in drivers
    {
        let (fixture, reports) = reporting("numbered otherwise");
        let driver = StandInDriver::new(fixture.xid);
        let target = fixture.window.surface_target();
        for (&(made, serial), epoch) in presents.iter().zip(1..) {
            target.pre_present_notify(
                Some(fixture_frame(epoch)),
                SwapChainStatistics::Presents(made),
            );
            driver.present(serial);
            fixture.window.request_redraw();
            run_for(&fixture.platform, Duration::from_millis(60)).expect("the loop turns");
        }
        fixture.window.request_redraw();
        run_for(&fixture.platform, Duration::from_millis(60)).expect("the loop turns");
        assert_eq!(reports.frames(), reported, "{numbers}");
        assert_eq!(
            reports_presentation(fixture.window.as_ref()),
            WindowCapability::Absent(CapabilityAbsence::NOT_ON_THIS_DEVICE),
            "{numbers}"
        );
    }
}

/// The server takes the presents of a window that is not on the screen too,
/// and copies them nowhere: no frame request says such a frame was shown. The
/// first one presented once the window is back is reported.
fn a_frame_of_a_window_not_on_the_screen_is_not_reported() {
    let (fixture, reports) = reporting("hidden");
    let driver = StandInDriver::new(fixture.xid);
    let target = fixture.window.surface_target();
    let present = |epoch: u64| {
        target.pre_present_notify(
            Some(fixture_frame(epoch)),
            SwapChainStatistics::Presents(epoch - 1),
        );
        driver.present(u32::try_from(epoch).expect("a small number"));
        fixture.window.request_redraw();
        run_for(&fixture.platform, Duration::from_millis(100)).expect("the loop turns");
        fixture.window.request_redraw();
        run_for(&fixture.platform, Duration::from_millis(60)).expect("the loop turns");
    };
    present(1);
    fixture
        .window
        .admit_and_apply(WindowCommand::Hide)
        .expect("the window hides");
    run_for(&fixture.platform, Duration::from_millis(200)).expect("the loop turns");
    present(2);
    fixture
        .window
        .admit_and_apply(WindowCommand::Show)
        .expect("the window shows");
    run_for(&fixture.platform, Duration::from_millis(200)).expect("the loop turns");
    present(3);
    assert_eq!(reports.frames(), [1, 3]);
}

/// A graphics driver reads the connection it is given on threads of its own, whenever it waits
/// for the server, and what it reads there of the window's is lost to the loop asleep on the
/// socket. So a driver that reads all the time comes by none of the window's events.
///
/// Red-check: name the loop's own connection as the target's display.
/// ```diff linux
/// src/owner/linux/x11/driver_connection.rs
/// -let raw = std::ptr::NonNull::new(self.xcb.get_raw_xcb_connection());
/// +let raw = std::ptr::NonNull::new(self.host.xcb().get_raw_xcb_connection());
/// ```
fn a_driver_takes_no_event_of_the_window() {
    let fixture = X11Fixture::open_with("read by a driver", RecordingWindowHandler::new());
    let target = fixture.window.surface_target();
    let display = target.display_handle().expect("an open window's display");
    let RawDisplayHandle::Xcb(display) = display.as_raw() else {
        panic!("an X11 window hands out an XCB display");
    };
    let connection = display.connection.expect("a live connection").as_ptr();
    #[expect(
        unsafe_code,
        reason = "a driver is handed the connection as a pointer, and reads it as one"
    )]
    // SAFETY: the target keeps the connection open until the end of this case, and the driver's
    // end, which `false` says does not own it, is joined before.
    let driver = unsafe { XCBConnection::from_raw_xcb_connection(connection, false) }
        .expect("the connection the target names is open");
    let done = AtomicBool::new(false);
    std::thread::scope(|scope| {
        let read = scope.spawn(|| {
            let mut taken = Vec::new();
            while !done.load(Ordering::SeqCst) {
                match driver.poll_for_event().expect("the server answers") {
                    Some(event) => taken.push(event),
                    None => std::thread::yield_now(),
                }
            }
            taken
        });
        for width in 300..320 {
            fixture
                .server
                .configure_window(fixture.xid, &ConfigureWindowAux::new().width(width))
                .expect("request");
            fixture.server.flush().expect("flush");
            run_for(&fixture.platform, Duration::from_millis(10)).expect("the loop turns");
        }
        done.store(true, Ordering::SeqCst);
        let taken = read.join().expect("the driver reads");
        let of_window =
            |event: &Event| matches!(event, Event::ConfigureNotify(_) | Event::Expose(_));
        assert!(!taken.iter().any(of_window), "{taken:?}");
    });
}

/// How long a window waits for the server to show the frame of a resize
/// before it answers its window manager all the same.
const SHOWN_LIMIT: Duration = Duration::from_millis(100);

/// The window manager asks for `value` and gives the window the width returned.
fn ask_to_resize(fixture: &X11Fixture, value: i64) -> f64 {
    let width = 400 + u16::try_from(value).expect("a small number");
    send_sync_request(&fixture.server, fixture.xid, value, false);
    fixture
        .server
        .configure_window(
            fixture.xid,
            &ConfigureWindowAux::new().width(u32::from(width)),
        )
        .expect("request");
    fixture.server.flush().expect("flush");
    f64::from(width)
}

/// Frames the raster thread had before a resize do not answer it: where it takes no more,
/// the window draws nothing at the new size yet, and the frame that follows is the answer.
///
/// Red-check: count what is on its way after such a frame as its own, and the window manager
/// goes on with a frame of the old size on the screen.
/// ```diff linux
/// src/window/linux/x11/window_presents.rs
/// -if self.drawn == drawn && (asks || self.turns.newest_sent().is_some()) {
/// -    return Drawn::NotYet;
/// -}
/// ```
fn a_resize_waits_past_the_frames_from_before_it() {
    let handler = RecordingWindowHandler::new();
    let fixture = X11Fixture::open_with("resized", Rc::clone(&handler));
    let driver = StandInDriver::new(fixture.xid);
    let target = fixture.window.surface_target();
    let [basic, _] = resize_counters(&fixture.server, fixture.xid);
    let reader = counter_reader();

    target.pre_present_notify(Some(fixture_frame(1)), SwapChainStatistics::Presents(0));
    driver.present(1);
    turn_until(&fixture, "the driver's first completion", || {
        reports_presentation(fixture.window.as_ref()) == WindowCapability::Native
    });

    // Whether the raster thread takes no frame, and the frame a handler at the width asked
    // for sends once it does.
    let is_full = Rc::new(Cell::new(false));
    let width = Rc::new(Cell::new(0.0_f64));
    let next = Rc::new(Cell::new(None));
    let refused = Rc::new(Cell::new(false));
    handler.react_to_frame({
        let (window, target) = (Rc::downgrade(&fixture.window), Arc::clone(&target));
        let (is_full, width) = (Rc::clone(&is_full), Rc::clone(&width));
        let (next, refused) = (Rc::clone(&next), Rc::clone(&refused));
        move |_| {
            let drawn = window
                .upgrade()
                .map(|window| window.state().content_size.get().width);
            if drawn != Some(width.get()) {
                return;
            }
            if is_full.get() {
                refused.set(true);
            } else if let Some(frame) = next.take() {
                target.frame_sent_notify(frame);
            }
        }
    });
    let presented_elsewhere = |frame: FrameStamp, before: u64| {
        let (target, redraw) = (Arc::clone(&target), fixture.window.redraw_requester());
        std::thread::spawn(move || {
            target.pre_present_notify(Some(frame), SwapChainStatistics::Presents(before));
            // As the runner does once a frame settled.
            redraw.request_redraw();
        })
        .join()
        .expect("the raster thread presents");
        driver.present(u32::try_from(before + 1).expect("a small number"));
    };

    // A machine too busy to look within the limit looks again.
    let mut presents = 1;
    let told = (1..=10).any(|value| {
        let (before, after) = (fixture_frame(presents + 1), fixture_frame(presents + 2));
        target.frame_sent_notify(before);
        is_full.set(true);
        refused.set(false);
        next.set(Some(after));
        width.set(ask_to_resize(&fixture, value));
        let asked = Instant::now();
        turn_until(&fixture, "a frame at the new size", || refused.get());
        let unanswered = |when: &str| {
            run_for(&fixture.platform, Duration::from_millis(10)).expect("the loop turns");
            let answered = counter_value(&reader, basic) == value;
            assert!(!answered || asked.elapsed() >= SHOWN_LIMIT, "{when}");
        };
        unanswered("the raster thread was full");

        is_full.set(false);
        presented_elsewhere(before, presents);
        turn_until(&fixture, "the frame drawn for the resize", || {
            next.get().is_none()
        });
        unanswered("the frame from before is shown, the one after it is not");
        presented_elsewhere(after, presents + 1);
        presents += 2;
        turn_until(&fixture, "the resize's answer", || {
            counter_value(&reader, basic) == value
        });
        asked.elapsed() < SHOWN_LIMIT
    });
    assert!(told, "the frame drawn for it answers it, before the limit");
}

/// A window whose driver's presents the server names answers a synchronised
/// resize once the frame at the new size is shown, not once it is handed to
/// the driver: a window manager told at the hand-over draws the new size
/// around content of the old one. One the raster thread has yet to present is
/// waited for the same way. A frame the driver never presents holds the
/// answer for [`SHOWN_LIMIT`] and no longer, though the loop has nothing else
/// to wake for.
fn a_resize_is_answered_once_its_frame_is_shown() {
    let handler = RecordingWindowHandler::new();
    let fixture = X11Fixture::open_with("resized", Rc::clone(&handler));
    let driver = StandInDriver::new(fixture.xid);
    let target = fixture.window.surface_target();
    let [basic, _] = resize_counters(&fixture.server, fixture.xid);
    let reader = counter_reader();

    target.pre_present_notify(Some(fixture_frame(1)), SwapChainStatistics::Presents(0));
    driver.present(1);
    turn_until(&fixture, "the driver's first completion", || {
        reports_presentation(fixture.window.as_ref()) == WindowCapability::Native
    });

    // The first frame at the width asked for hands one present over, which
    // the driver makes only when the test says so.
    let made = Rc::new(Cell::new(1));
    let width = Rc::new(Cell::new(0.0_f64));
    let handed_over = Rc::new(Cell::new(None));
    // The epoch of the newest frame, which not every present follows.
    let newest = Rc::new(Cell::new(1));
    // Whether that frame is sent to another thread, which presents it later.
    let sends = Rc::new(Cell::new(false));
    // The newest frame whose present a frame request reported.
    let reported = Rc::new(Cell::new(1));
    handler.react_to_frame({
        let (window, target) = (Rc::downgrade(&fixture.window), Arc::clone(&target));
        let (made, width, handed_over, newest, sends, reported) = (
            Rc::clone(&made),
            Rc::clone(&width),
            Rc::clone(&handed_over),
            Rc::clone(&newest),
            Rc::clone(&sends),
            Rc::clone(&reported),
        );
        move |request| {
            if let Some(presented) = request.presented {
                reported.set(presented.frame.epoch.get());
            }
            let drawn = window
                .upgrade()
                .map(|window| window.state().content_size.get().width);
            if handed_over.get().is_none() && drawn == Some(width.get()) {
                newest.set(newest.get() + 1);
                let frame = fixture_frame(newest.get());
                if sends.get() {
                    target.frame_sent_notify(frame);
                } else {
                    target.pre_present_notify(
                        Some(frame),
                        SwapChainStatistics::Presents(made.replace(made.get() + 1)),
                    );
                }
                handed_over.set(Some(Instant::now()));
            }
        }
    });
    // The window manager asks for `value` and resizes the window; when the
    // frame for it was handed over.
    let resize = |value: i64| {
        handed_over.set(None);
        width.set(ask_to_resize(&fixture, value));
        turn_until(&fixture, "the frame at the new size", || {
            handed_over.get().is_some()
        });
        handed_over.get().expect("the frame was drawn")
    };

    // A machine too busy to look within the limit looks again.
    let told = (1..=10).any(|value| {
        let handed_over = resize(value);
        let unshown = counter_value(&reader, basic);
        let looked_in_time = handed_over.elapsed() < SHOWN_LIMIT;
        if looked_in_time {
            assert_ne!(unshown, value, "drawn, and not shown yet");
        }
        driver.present(u32::try_from(made.get()).expect("a small number"));
        turn_until(&fixture, "the resize's answer", || {
            counter_value(&reader, basic) == value
        });
        let told = looked_in_time && handed_over.elapsed() < SHOWN_LIMIT;
        // One answered by the limit makes the next resize wait for nothing,
        // until the window hears of a present again.
        turn_until(&fixture, "the report of the present", || {
            fixture.window.request_redraw();
            reported.get() == newest.get()
        });
        told
    });
    assert!(
        told,
        "the showing answers the resize, before the limit does"
    );

    // A frame that another thread presents after its handler returned: the resize waits for
    // that present too, for nothing where nothing in the frame had changed, and for the next
    // frame where that one was not drawn.
    let mut values = 11..;
    for end in [FrameEnd::Presented, FrameEnd::Unchanged, FrameEnd::Undrawn] {
        let told = values.by_ref().take(10).any(|value| {
            sends.set(true);
            let drawn = resize(value);
            sends.set(false);
            let unanswered = |when: &str| {
                let answered = counter_value(&reader, basic) == value;
                assert!(!answered || drawn.elapsed() >= SHOWN_LIMIT, "{when}");
            };
            unanswered("not presented yet");
            let frame = fixture_frame(newest.get());
            let raster = Arc::clone(&target);
            let redraw = fixture.window.redraw_requester();
            let presents = made.get();
            std::thread::spawn(move || {
                match end {
                    FrameEnd::Presented => raster
                        .pre_present_notify(Some(frame), SwapChainStatistics::Presents(presents)),
                    FrameEnd::Unchanged => {
                        raster.frames_settled_notify(SettledFrames::Unchanged(frame));
                    }
                    FrameEnd::Undrawn => {
                        raster.frames_settled_notify(SettledFrames::Undrawn(frame));
                    }
                }
                // As the runner does once a frame settled.
                redraw.request_redraw();
            })
            .join()
            .expect("the raster thread tells");
            if end != FrameEnd::Unchanged {
                run_for(&fixture.platform, Duration::from_millis(20)).expect("the loop turns");
                unanswered("the driver's, and not shown yet, or not drawn");
                if end == FrameEnd::Presented {
                    made.set(presents + 1);
                } else {
                    // The renderer's next try, drawn on the window's thread.
                    handed_over.set(None);
                    fixture.window.request_redraw();
                    turn_until(&fixture, "the frame drawn again", || {
                        handed_over.get().is_some()
                    });
                    unanswered("drawn now, and not shown yet");
                }
                driver.present(u32::try_from(made.get()).expect("a small number"));
            }
            turn_until(&fixture, "the resize's answer", || {
                counter_value(&reader, basic) == value
            });
            drawn.elapsed() < SHOWN_LIMIT
        });
        assert!(told, "answered before the limit: {end:?}");
    }

    // Read from another thread: this one is in the loop, which must wake for
    // the limit by itself.
    let value = values.next().expect("a number");
    let answered = std::thread::spawn(move || {
        let reader = counter_reader();
        let given_up = Instant::now() + Duration::from_secs(10);
        while counter_value(&reader, basic) != value {
            assert!(Instant::now() < given_up, "the resize is answered");
            std::thread::sleep(Duration::from_millis(2));
        }
        Instant::now()
    });
    let handed_over = resize(value);
    run_for(&fixture.platform, Duration::from_secs(2)).expect("the loop turns");
    let waited = answered.join().expect("the counter is read") - handed_over;
    assert!(
        (SHOWN_LIMIT..Duration::from_secs(1)).contains(&waited),
        "a frame that is never shown held the answer for {waited:?}"
    );
}

/// What comes of a frame that another thread was to present.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FrameEnd {
    Presented,
    Unchanged,
    Undrawn,
}

/// How long a frame waits for a server that completes none of its window's
/// presents before it goes ahead.
const HOLD_GRACE: Duration = Duration::from_secs(1);

/// How long the calling thread has run on a processor.
fn time_on_processor() -> Duration {
    let read = std::fs::read_to_string("/proc/thread-self/schedstat").expect("the kernel counts");
    let nanos = read.split(' ').next().expect("a first field");
    Duration::from_nanos(nanos.parse::<u64>().expect("nanoseconds"))
}

/// The frames a window drew: how many, and when the last one was.
#[derive(Default)]
struct Drawn {
    frames: Cell<u32>,
    last: Cell<Option<Instant>>,
}

impl Drawn {
    /// A handler that counts into `drawn`.
    fn handler(drawn: &Rc<Self>) -> Rc<RecordingWindowHandler> {
        let handler = RecordingWindowHandler::new();
        let drawn = Rc::clone(drawn);
        handler.react_to_frame(move |_| {
            drawn.frames.set(drawn.frames.get() + 1);
            drawn.last.set(Some(Instant::now()));
        });
        handler
    }

    fn frames(&self) -> u32 {
        self.frames.get()
    }
}

/// A window whose swap chain holds a present is asked for no frame until the server
/// completes it, and one whose frames take longer than a refresh for none while the
/// chain holds as many as it can, so no frame ends in a wait for the driver;
/// meanwhile the platform's other window has its frames, and the loop
/// sleeps. A server that completes none lets the frame go ahead after
/// [`HOLD_GRACE`], and one that never completed a present of the chain before
/// holds nothing of the next one. The frame a window manager waits for as it
/// resizes the window goes to a chain of the new size, and one of a hidden window
/// to none, so neither waits. A driver whose completions name nothing holds no
/// frame back.
///
/// Red-check: hold back every frame while the chain is full, and the resized
/// window and the hidden one each wait a grace out.
/// ```diff linux
/// src/window/linux/x11/window_presents.rs
/// -let chain = self.in_flight.chain().filter(|_| awaits);
/// +let chain = self.in_flight.chain();
/// ```
fn a_frame_starts_once_the_swap_chain_has_room_for_it() {
    let window = Rc::new(Drawn::default());
    let fixture = X11Fixture::open_with("room", Drawn::handler(&window));
    let others = Rc::new(Drawn::default());
    let other = fixture
        .platform
        .open_window(WindowOptions::default(), Drawn::handler(&others))
        .expect("an X11 window opens");
    let driver = StandInDriver::new(fixture.xid);
    let target = fixture.window.surface_target();
    // The chain is about to make its present after `made` others.
    let stamps = Cell::new(0);
    let hand_over = |made: u32| {
        stamps.set(stamps.get() + 1);
        target.pre_present_notify(
            Some(fixture_frame(stamps.get())),
            SwapChainStatistics::Presents(u64::from(made)),
        );
    };
    let turn = |millis| {
        run_for(&fixture.platform, Duration::from_millis(millis)).expect("the loop turns");
    };
    let draws = |what: &str| {
        let drawn = window.frames();
        fixture.window.request_redraw();
        turn_until(&fixture, what, || window.frames() > drawn);
    };

    // Before the first completion the window does not know that any will name
    // its presents: two at once hold nothing back.
    target.swap_chain_notify(Some(NewSwapChain::new(FrameLatency::Balanced)));
    hand_over(0);
    hand_over(1);
    draws("a frame of a driver that told nothing");
    driver.present(1);
    driver.present(2);
    turn_until(&fixture, "the driver's completions", || {
        reports_presentation(fixture.window.as_ref()) == WindowCapability::Native
    });

    // A frame waits for the present in the chain only until that is sure to have
    // missed its refresh, and where the server names no period not at all: it goes long
    // before its grace, with nothing completed, and those after it need room alone.
    driver.settle();
    turn(100);
    target.swap_chain_notify(Some(NewSwapChain::new(FrameLatency::Balanced)));
    hand_over(0);
    let asked = Instant::now();
    draws("a frame over a present the server keeps");
    assert!(asked.elapsed() < HOLD_GRACE, "{:?}", asked.elapsed());

    // Whether a round of a full chain ended before the frame's grace did: on a
    // machine that stood still for so long the frame goes ahead by right, and the
    // round shows nothing.
    let round = |latency: FrameLatency| {
        // Whatever the presents before left behind is on the screen.
        driver.settle();
        turn(100);
        target.swap_chain_notify(Some(NewSwapChain::new(latency)));
        for made in 1..latency.frames() {
            hand_over(made - 1);
            draws("a frame with room left");
        }
        hand_over(latency.frames() - 1);

        let (drawn, other_drawn) = (window.frames(), others.frames());
        let (asked, spent) = (Instant::now(), time_on_processor());
        fixture.window.request_redraw();
        other.request_redraw();
        turn(300);
        let (held, other_held) = (window.frames() == drawn, others.frames() == other_drawn);
        let spent = time_on_processor().saturating_sub(spent);

        // The server shows the oldest: the frame asked for long ago starts.
        driver.present(1);
        turn_until(&fixture, "the frame", || window.frames() > drawn);
        let in_time = asked.elapsed() < HOLD_GRACE;
        for later in 1..latency.frames() {
            driver.present(later + 1);
        }
        if in_time {
            assert!(held, "{latency:?}: the chain is full");
            assert!(
                !other_held,
                "{latency:?}: the other window's frame waits for nothing"
            );
            assert!(
                spent < Duration::from_millis(100),
                "{latency:?}: the loop sleeps while the frame waits, and ran for {spent:?}"
            );
        }
        in_time
    };
    for latency in [FrameLatency::Balanced, FrameLatency::Low] {
        assert!(
            (0..10).any(|_| round(latency)),
            "{latency:?}: the completion starts the frame, before its grace is over"
        );
    }

    // A frame the raster thread has keeps its room, and the next one is told of it as that
    // ends without a present: the loop wakes though no completion comes.
    let woken = |_| {
        driver.settle();
        turn(100);
        target.swap_chain_notify(Some(NewSwapChain::new(FrameLatency::Low)));
        let ended = fixture_frame(stamps.get() + 1);
        target.frame_sent_notify(ended);
        let drawn = window.frames();
        let asked = Instant::now();
        fixture.window.request_redraw();
        let raster = Arc::clone(&target);
        let raster = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            let ends = Instant::now();
            raster.frames_settled_notify(SettledFrames::Undrawn(ended));
            ends
        });
        // Asleep until the frame before it ended, or until the grace did.
        turn(1_200);
        let ends = raster.join().expect("the raster thread tells");
        assert_eq!(window.frames(), drawn + 1, "one frame was asked for");
        let started = window.last.get().expect("a frame was drawn");
        let in_time = started - asked < HOLD_GRACE;
        assert!(started > ends || !in_time, "it has no room of its own");
        in_time
    };
    assert!(
        (0..5).any(woken),
        "the end of the frame before it starts it"
    );

    // One present that is never made: the frame waits its grace out, and the
    // loop wakes for it with nothing else to wake for.
    hand_over(0);
    driver.present(1);
    driver.settle();
    turn(100);
    hand_over(1);
    let drawn = window.frames();
    fixture.window.request_redraw();
    let asked = Instant::now();
    turn(2_000);
    assert!(window.frames() > drawn, "the frame goes ahead");
    let waited = window.last.get().expect("a frame was drawn") - asked;
    assert!(
        (HOLD_GRACE..HOLD_GRACE * 2).contains(&waited),
        "a present that is never shown held the frame for {waited:?}"
    );

    // The next chain has all of its own room, and that present none of it. A
    // frame that is held back takes the grace, at least, however often it is
    // asked for.
    let prompt = |what: &str, ask: &dyn Fn()| {
        let drawn = window.frames();
        let asked = Instant::now();
        ask();
        turn_until(&fixture, what, || window.frames() > drawn);
        let waited = window.last.get().expect("a frame was drawn") - asked;
        assert!(waited < HOLD_GRACE, "{what} came after {waited:?}");
    };
    let redraw = || fixture.window.request_redraw();
    target.swap_chain_notify(Some(NewSwapChain::new(FrameLatency::Low)));
    prompt("the first frame of another chain", &redraw);
    hand_over(0);

    // Full again, and resized by a window manager that waits for the frame: the
    // frame is drawn for a chain of the new size.
    prompt("the frame a window manager waits for", &|| {
        send_sync_request(&fixture.server, fixture.xid, 1, false);
        fixture
            .server
            .configure_window(fixture.xid, &ConfigureWindowAux::new().width(432))
            .expect("request");
        fixture.server.flush().expect("flush");
    });

    // Full still, and hidden: its frame presents nothing.
    fixture
        .window
        .admit_and_apply(WindowCommand::Hide)
        .expect("a window hides");
    turn(100);
    prompt("a frame of a hidden window", &redraw);
    other.close_for_cleanup();
}

/// A window that asks for a frame in each, over a driver whose presents the server tells
/// nothing of, as Mesa's software one, draws about as many as a display of 60 Hz shows, the
/// rate taken where a server names none, and not as many as the processor can. The host
/// leaves alone the frames of a chain whose presents wait for no refresh.
///
/// Red-check: start each frame at once, and thousands of them are drawn; hold those of any
/// chain, and `Mailbox` draws no more.
/// ```diff linux
/// src/window/linux/x11/window_presents.rs
/// -let held = awaits && self.waits_for_refresh;
/// +let held = false;
/// ```
/// ```diff linux
/// src/window/linux/x11/window_presents.rs
/// -let held = awaits && self.waits_for_refresh;
/// +let held = awaits;
/// ```
fn a_window_nobody_completes_presents_of_animates_at_its_display_rate() {
    const RUN: Duration = Duration::from_millis(600);
    let drawn = Rc::new(Cell::new(0_u64));
    let window: Rc<RefCell<Option<Rc<dyn HostWindow>>>> = Rc::default();
    let handler = RecordingWindowHandler::new();
    let (count, animated) = (Rc::clone(&drawn), Rc::clone(&window));
    handler.react_to_frame(move |_| {
        let window = animated.borrow().clone();
        if let Some(window) = window {
            let made = count.replace(count.get() + 1);
            window.surface_target().pre_present_notify(
                Some(fixture_frame(made + 1)),
                SwapChainStatistics::Presents(made),
            );
            window.request_redraw();
        }
    });
    let fixture = X11Fixture::open_with("animates", handler);
    let target = fixture.window.surface_target();
    target.swap_chain_notify(Some(NewSwapChain::new(FrameLatency::Low)));
    window.replace(Some(Rc::clone(&fixture.window)));
    fixture.window.request_redraw();
    let started = Instant::now();
    run_for(&fixture.platform, RUN).expect("the loop turns");
    // Nine tenths of a refresh of 60 Hz is 15 ms.
    let shown = u64::try_from(started.elapsed().as_millis() / 15).expect("a short run");
    let frames = drawn.get();
    assert!(
        (2..=shown + 2).contains(&frames),
        "{frames} frames, {shown}"
    );

    let unheld = NewSwapChain::new(FrameLatency::Low).presented_in(PresentedMode::Mailbox);
    target.swap_chain_notify(Some(unheld));
    run_for(&fixture.platform, RUN).expect("the loop turns");
    let unheld = drawn.get() - frames;
    window.replace(None);
    assert!(unheld > 3 * shown, "{unheld} frames, {shown}");
}

/// A wake deadline that moves with each answer, as the runtime's does while a
/// frame is on its way, does not wake the loop while the only window's frame
/// waits for its swap chain, and the completion that ends the wait does.
///
/// Red-check: arm the deadline whatever the windows wait for, and the loop asks
/// for it hundreds of times.
/// ```diff linux
/// src/owner/linux/x11.rs
/// -deadline_wake(armed, self.windows.frame_hold())
/// +armed
/// ```
fn a_moving_deadline_sleeps_while_a_frame_waits_for_its_chain() {
    struct QuitAtEnd(PlatformProxy);
    impl Drop for QuitAtEnd {
        fn drop(&mut self) {
            let _ = self.0.request_quit();
        }
    }
    let platform = Box::new(X11Platform::try_new().expect("the X11 platform"));
    let (drawn, asked) = (Arc::new(AtomicU32::new(0)), Arc::new(AtomicU32::new(0)));
    let moving = Arc::new(AtomicBool::new(false));
    let (opened, window) = std::sync::mpsc::channel();
    let app = with_log({
        let (drawn, asked, moving) = (Arc::clone(&drawn), Arc::clone(&asked), Arc::clone(&moving));
        move |log, owner| {
            log.answer_deadline_with(move || {
                asked.fetch_add(1, Ordering::SeqCst);
                moving
                    .load(Ordering::SeqCst)
                    .then(|| Instant::now() + Duration::from_millis(1))
            });
            let handler = RecordingWindowHandler::new();
            let window = owner
                .open_window(WindowOptions::default(), Rc::clone(&handler) as _)?
                .try_ready()?;
            let target = window.surface_target();
            target.swap_chain_notify(Some(NewSwapChain::new(FrameLatency::Low)));
            handler.react_to_frame(move |_| {
                let made = drawn.fetch_add(1, Ordering::SeqCst);
                target.pre_present_notify(None, SwapChainStatistics::Presents(u64::from(made)));
            });
            opened
                .send((
                    xid_of(window.as_ref()),
                    window.redraw_requester(),
                    owner.proxy(),
                ))
                .expect("the test waits for the window");
            Ok(())
        }
    });
    let display = std::thread::spawn(move || {
        let (xid, redraw, proxy) = window
            .recv_timeout(Duration::from_secs(10))
            .expect("the window opens");
        let _quit = QuitAtEnd(proxy);
        let settle = || std::thread::sleep(Duration::from_millis(100));
        let wait_for = |frames: u32| {
            let started = Instant::now();
            while drawn.load(Ordering::SeqCst) < frames {
                assert!(started.elapsed() < Duration::from_secs(5), "frame {frames}");
                std::thread::sleep(Duration::from_millis(1));
            }
        };
        redraw.request_redraw();
        wait_for(1);
        settle();
        let driver = StandInDriver::new(xid);
        let shown = Cell::new(0);
        let show_up_to = |last: u32| {
            for present in shown.replace(last) + 1..=last {
                driver.present(present);
            }
        };
        // Whether a round ended before the grace of the frame it holds back did: on
        // a machine that stood still for so long the frame goes ahead by right, and
        // the round shows nothing.
        let round = || {
            // The server completes the presents of the frames drawn so far. The
            // first of them tells that its completions name the window's.
            let made = drawn.load(Ordering::SeqCst);
            show_up_to(made);
            driver.settle();
            settle();
            redraw.request_redraw();
            wait_for(made + 1);

            moving.store(true, Ordering::SeqCst);
            let held = Instant::now();
            redraw.request_redraw();
            settle();
            let before = asked.load(Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(250));
            let frames = drawn.load(Ordering::SeqCst);
            let woke = asked.load(Ordering::SeqCst) - before;
            moving.store(false, Ordering::SeqCst);
            show_up_to(made + 1);
            wait_for(made + 2);
            let in_time = held.elapsed() < HOLD_GRACE;
            if in_time {
                assert_eq!(frames, made + 1, "the chain is full");
                assert!(woke <= 5, "the loop woke {woke} times");
            }
            in_time
        };
        assert!(
            (0..10).any(|_| round()),
            "the completion starts the frame, before its grace is over"
        );
    });
    platform.run(app).expect("the loop runs");
    display.join().expect("the display's thread");
}
