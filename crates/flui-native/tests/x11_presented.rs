//! When the X server shows a window's frame, on a real server: a client of the
//! test's own presents pixmaps to the window through the Present extension, as
//! a GPU driver's swap chain does, and the window's next frame request carries
//! what the server says of them. A software Vulkan driver puts its images on
//! an Xvfb without the extension, so no renderer here completes a present.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use flui_native::testing::x11::run_for;
use flui_native::{HostWindow, Platform as _};
use flui_platform::{
    CapabilityAbsence, EventTime, FramePresented, SwapChainStatistics, WindowCapability,
    WindowCommand, WindowOptions,
};
use flui_testing::window_commands::AdmitAndApply as _;
use flui_testing::window_conformance::fixture_frame;
use flui_testing::window_handler::RecordingWindowHandler;
use x11rb::connection::Connection as _;
use x11rb::protocol::present::{self, ConnectionExt as _};
use x11rb::protocol::xproto::{ConnectionExt as _, Pixmap, WindowClass};
use x11rb::rust_connection::RustConnection;

use crate::cases::{X11Fixture, atom, turn_until};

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
];

/// A GPU driver's part in a present: its own connection, and an image the
/// size of nothing in particular.
pub(crate) struct StandInDriver {
    server: RustConnection,
    window: u32,
    image: Pixmap,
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
        Self {
            server,
            window,
            image,
        }
    }

    /// Present the image at the next refresh, as present `serial`.
    pub(crate) fn present(&self, serial: u32) {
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
