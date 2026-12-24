//! The X11 lane against a real app in a real window: the scenario app (`examples/scenario_app.rs`)
//! launched on a desktop of the test's own (`linux_desktop`), read through AT-SPI as Orca reads
//! it, captured through `GetImage`, and driven through XTEST.

use std::path::Path;
use std::time::{Duration, Instant};

use flui_driver::coordinates::DevicePoint;
use flui_driver::lane::x11::held::WHEEL_STEP;
use flui_driver::lane::x11::{STOPPED_WATCHING, X11Guard};
use flui_driver::lane::{ActivityGuard, Delivered, Lane};
use flui_driver::os_input::OsDevice;
use flui_driver::protocol::input::{
    ActionSequence, DeviceClass, InputKind, InputSource, KeyAction, PointerAction, PointerButton,
    PointerDevice,
};
use flui_driver::protocol::report::Report;
use flui_driver::protocol::verdict::Verdict;
use flui_driver::protocol::wait::WaitEnd;
use flui_driver::protocol::wire::Role;
use flui_driver::steps::OsEvent;
use flui_driver::{Driver, Error, InputPath, InputPolicy, Locator, expect};

use crate::linux_desktop::{Desktop, app_window, foreign_motion_on, give_keyboard, pointer_to};
use crate::scenarios::{self, certify};
use crate::trees::find;

/// Waits for the app's window to show its controls.
fn shown(driver: &mut Driver) {
    let mut window = driver.main_window().expect("the app shows a window");
    expect(window.locate(Locator::identifier("like")))
        .timeout(Duration::from_secs(30))
        .to_have_count(1)
        .expect("the gallery shows its like button");
}

fn failed(report: &Report) -> Vec<&flui_driver::protocol::report::Check> {
    report
        .checks()
        .iter()
        .filter(|check| check.outcome.verdict() != Verdict::Pass)
        .collect()
}

/// The scenarios the headless tests run pass unchanged in the app's own window: through the
/// agent's synthetic input, and through the X server's, as a person's hand sends it.
#[test]
fn one_list_of_scenarios_runs_in_the_window_and_through_the_x_server() {
    let Some(desktop) = Desktop::start() else {
        return;
    };
    for path in [InputPath::Synthetic, InputPath::Os] {
        crate::device::run_each(|| {
            desktop
                .session("controls")
                .with_input_policy(InputPolicy::require(path))
        });
    }
}

#[test]
fn at_spi_reads_and_invokes_the_app_as_a_screen_reader_does() {
    let Some(desktop) = Desktop::start() else {
        return;
    };
    let mut driver = desktop.session("controls");
    shown(&mut driver);
    let mut window = driver.main_window().expect("a window");
    let tree = window.os_tree().expect("AT-SPI reads the window");
    let like = find(&tree, "like").expect("AT-SPI shows like");
    assert_eq!(like.role, Role::Button, "{like:?}");
    assert_eq!(like.native_role, "button");
    assert_eq!(like.name.as_deref(), Some("Like"));
    assert!(like.rect.is_some(), "AT-SPI places it on the screen");
    let projection = window.compare_projection().expect("both trees read");
    assert!(
        projection.is_equal(),
        "AT-SPI shows what the app published: {:#?}\napp:\n{}\nos:\n{}",
        projection.differences(),
        projection.app,
        projection.os
    );
    window.os_invoke("like").expect("AT-SPI clicks like");
    expect(window.locate(Locator::identifier("likes")))
        .to_have_name("Likes: 1")
        .expect("the action reached the app");
    assert!(matches!(
        window.os_invoke("nothing-here"),
        Err(Error::NotFound { .. })
    ));
}

#[test]
fn every_role_reads_back_as_its_at_spi_role() {
    let Some(desktop) = Desktop::start() else {
        return;
    };
    let mut driver = desktop.session("roles");
    let mut window = driver.main_window().expect("a window");
    expect(window.locate(Locator::named("button fixture")))
        .timeout(Duration::from_secs(30))
        .to_have_count(1)
        .expect("the roles page shows");
    let mut report = Report::new();
    driver.run_scenario(&mut report, "roles", scenarios::roles);
    assert_eq!(report.verdict(), Verdict::Pass, "{:#?}", failed(&report));
}

/// Waits for the app to settle: no frame pending and none in flight.
fn settle(window: &mut flui_driver::Window<'_>) {
    let settled = window
        .wait_until(
            flui_driver::protocol::wait::Condition::Settled,
            Duration::from_secs(30),
        )
        .expect("the app answers");
    assert_eq!(
        settled.end,
        WaitEnd::Satisfied,
        "the app settled: {settled:?}"
    );
}

/// Whether `capture` shows more than one flat colour, sampled every fourth pixel.
fn drawn(capture: &flui_driver::pixels::Image) -> bool {
    let first = capture.pixel(0, 0);
    (0..capture.height())
        .step_by(4)
        .flat_map(|y| (0..capture.width()).step_by(4).map(move |x| (x, y)))
        .any(|(x, y)| capture.pixel(x, y) != first)
}

/// The server's image of `window`, captured until `done` holds of it or `within` passed: the
/// app's present reaches the server from its raster thread, after the frame that settled.
fn capture_until(
    window: &mut flui_driver::Window<'_>,
    within: Duration,
    done: impl Fn(&flui_driver::pixels::Image) -> bool,
) -> flui_driver::pixels::Image {
    let deadline = Instant::now() + within;
    loop {
        let capture = window
            .capture(flui_driver::pixels::CaptureSource::Os)
            .expect("the server captures the window")
            .image()
            .clone();
        if done(&capture) || Instant::now() >= deadline {
            break capture;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn the_server_captures_the_apps_window_alone() {
    let Some(desktop) = Desktop::start() else {
        return;
    };
    let mut driver = desktop.session("controls");
    shown(&mut driver);
    let mut window = driver.main_window().expect("a window");
    let placement = window.placement().expect("a placement");
    // The app maps its window after the first frame presented, and X keeps nothing a client drew
    // into a window that was not mapped: the map's `Expose` asks for the frame that draws the
    // window in full. The present of that frame reaches the server from the app's raster thread,
    // after the settled answer, so the image is read again until it shows what was drawn.
    settle(&mut window);
    let capture = capture_until(&mut window, Duration::from_secs(5), drawn);
    let device = |logical: f64| (logical * placement.scale).round() as u32;
    assert_eq!(
        (capture.width(), capture.height()),
        (device(placement.size.width), device(placement.size.height)),
        "the capture is the window's surface, at its scale"
    );
    assert!(
        drawn(&capture),
        "the app drew its controls, not one flat colour, within 5 s of settling"
    );
}

/// What another window covered is drawn again once it goes: X keeps no copy of what the app drew
/// there, and the window's `Expose` asks the app for a frame that draws all of it, though nothing
/// in the app changed.
#[test]
fn the_app_draws_again_what_another_window_uncovers() {
    use x11rb::connection::Connection as _;
    use x11rb::protocol::xproto::{ConnectionExt as _, CreateWindowAux, WindowClass};
    // Drawn by nothing in the scenario app.
    const COVER: [u8; 4] = [255, 0, 255, 255];
    let Some(desktop) = Desktop::start() else {
        return;
    };
    let mut driver = desktop.session("controls");
    shown(&mut driver);
    let mut window = driver.main_window().expect("a window");
    // The pointer off the window and the cover, so no hover gives the app a repaint of its own.
    pointer_to(&desktop.display, 1279, 1023);
    settle(&mut window);
    assert!(
        drawn(&capture_until(&mut window, Duration::from_secs(5), drawn)),
        "the app drew its controls"
    );
    let (server, screen) = x11rb::rust_connection::RustConnection::connect(Some(&desktop.display))
        .expect("the X server answers");
    let root = &server.setup().roots[screen];
    let app = app_window(&server, screen);
    let at = server
        .get_geometry(app)
        .expect("request")
        .reply()
        .expect("the window's geometry");

    // Over the window's left half only: a window covered whole reads occluded, and the frame it
    // takes when it is seen again draws it in full whatever this test is about.
    let cover = server.generate_id().expect("an id");
    server
        .create_window(
            root.root_depth,
            cover,
            root.root,
            at.x,
            at.y,
            at.width / 2,
            at.height,
            0,
            WindowClass::INPUT_OUTPUT,
            0,
            &CreateWindowAux::new()
                .override_redirect(1)
                .background_pixel(0x00ff_00ff),
        )
        .expect("request");
    server.map_window(cover).expect("request");
    server.destroy_window(cover).expect("request");
    server
        .get_input_focus()
        .expect("request")
        .reply()
        .expect("a round trip");

    let shows_cover = |capture: &flui_driver::pixels::Image| {
        (0..capture.height())
            .step_by(4)
            .flat_map(|y| (0..capture.width()).step_by(4).map(move |x| (x, y)))
            .any(|(x, y)| capture.pixel(x, y) == Some(COVER))
    };
    settle(&mut window);
    let capture = capture_until(&mut window, Duration::from_secs(5), |capture| {
        !shows_cover(capture)
    });
    assert!(
        !shows_cover(&capture),
        "the app drew again what the cover left, within 5 s of settling"
    );
}

/// The guard watches XInput 2's raw events: it starts and stops, and input another client fakes
/// through XTEST, which comes from the same devices as the lane's, is foreign, since the lane
/// sent none of it.
#[test]
fn the_guard_takes_input_another_client_fakes_for_the_persons() {
    let Some(desktop) = Desktop::start() else {
        return;
    };
    let mut guard = X11Guard::new(Some(desktop.display.clone()));
    guard.arm().expect("the guard selects the raw events");
    assert_eq!(guard.foreign_input(), None, "nobody touched this server");
    desktop.foreign_motion();
    let deadline = Instant::now() + Duration::from_secs(5);
    let foreign = loop {
        if let Some(foreign) = guard.foreign_input() {
            break Some(foreign);
        }
        if Instant::now() >= deadline {
            break None;
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    assert!(
        foreign.is_some_and(|foreign| foreign.description != STOPPED_WATCHING),
        "the other client's motion is foreign input"
    );
    guard.disarm();
    guard.arm().expect("a guard arms again after it disarmed");
    assert_eq!(
        guard.foreign_input(),
        None,
        "a fresh arm forgets the last run"
    );
    guard.disarm();
}

/// The lane's own check, before a sequence's first event, refuses a device XTEST cannot fake and
/// a chord the desktop takes, and lets an app's chord through.
#[test]
fn the_lanes_check_refuses_what_xtest_cannot_send_or_the_desktop_takes() {
    let Some(desktop) = Desktop::start() else {
        return;
    };
    let mut lane = desktop.lane(std::process::id());
    let touch = [OsEvent::PointerDown {
        pointer: "touch".into(),
        device: PointerDevice::Touch,
        button: PointerButton::Primary,
        at: DevicePoint::new(10, 10),
    }];
    let refused = lane.check(&touch);
    assert!(
        matches!(
            &refused,
            Err(Error::NotSupported { capability: Some(capability), .. })
                if capability == "os_input_device"
        ),
        "{refused:?}"
    );
    let endless_scroll = [OsEvent::Scroll {
        at: DevicePoint::new(10, 10),
        delta_x: 0,
        delta_y: i32::MAX,
    }];
    let refused = lane.check(&endless_scroll);
    assert!(
        matches!(
            &refused,
            Err(Error::NotSupported { capability: Some(capability), .. })
                if capability == "os_input_device"
        ),
        "a scroll of millions of clicks: {refused:?}"
    );
    let switch_terminal = [
        OsEvent::KeyDown("Control".into()),
        OsEvent::KeyDown("Alt".into()),
        OsEvent::KeyDown("F2".into()),
    ];
    let refused = lane.check(&switch_terminal);
    assert!(
        matches!(
            &refused,
            Err(Error::NotSupported { capability: Some(capability), .. })
                if capability == "os_shell_hotkey"
        ),
        "{refused:?}"
    );
    let select_all = [
        OsEvent::KeyDown("Control".into()),
        OsEvent::KeyDown("a".into()),
        OsEvent::KeyUp("a".into()),
        OsEvent::KeyUp("Control".into()),
        OsEvent::Text("Grüße 日本".into()),
    ];
    lane.check(&select_all)
        .expect("an app's chord and any text pass");
}

/// The conformance row a platform's run reports, through the X11 lane: the scenario the headless
/// target runs in CI (`scenarios::the_conformance_scenario_passes_on_the_headless_target`).
#[test]
fn the_conformance_scenario_runs_through_the_os_lane() {
    let Some(desktop) = Desktop::start() else {
        return;
    };
    let mut driver = desktop.session("controls");
    shown(&mut driver);
    certify(&mut driver, "conformance", &[OsDevice::Mouse]);
    let mut report = Report::new();
    driver.run_scenario(&mut report, "conformance", scenarios::conformance);
    assert_eq!(report.lane(), Some("x11"));
    assert!(
        !report.announcements().is_empty(),
        "an OS run is announced before its first event"
    );
    assert_eq!(report.verdict(), Verdict::Pass, "{:#?}", failed(&report));
}

/// The certification runs of the device checks, through the X11 lane: the gallery, the
/// accessibility checks and the notes pass; the input checks cannot be verified for touch and pen,
/// which XTEST does not fake, and pass for the mouse, the wheel and keys.
#[test]
fn the_device_check_scenarios_run_through_the_os_lane() {
    type ScenarioFn = fn(&mut Driver, &mut Report) -> flui_driver::Result<()>;
    let rows: [(&str, &str, ScenarioFn, &[OsDevice], Verdict); 5] = [
        (
            "x11-gallery",
            "controls",
            scenarios::gallery,
            &[OsDevice::Mouse, OsDevice::Keyboard],
            Verdict::Pass,
        ),
        (
            "x11-a11y",
            "controls",
            scenarios::accessibility,
            &[],
            Verdict::Pass,
        ),
        (
            "x11-input",
            "controls",
            scenarios::input,
            &[
                OsDevice::Mouse,
                OsDevice::Touch,
                OsDevice::Pen,
                OsDevice::Keyboard,
            ],
            Verdict::CannotVerify,
        ),
        (
            "x11-notes",
            "notes",
            scenarios::notes,
            &[OsDevice::Keyboard, OsDevice::Mouse],
            Verdict::Pass,
        ),
        (
            "x11-keyboard",
            "keys",
            scenarios::keyboard,
            &[OsDevice::Keyboard],
            Verdict::Pass,
        ),
    ];
    let Some(desktop) = Desktop::start() else {
        return;
    };
    for (name, app, scenario, devices, expected) in rows {
        let mut driver = desktop.session(app);
        certify(&mut driver, name, devices);
        let mut report = Report::new();
        driver.run_scenario(&mut report, name, scenario);
        assert_eq!(report.verdict(), expected, "{name}: {:#?}", failed(&report));
        if expected == Verdict::CannotVerify {
            let refused: Vec<&flui_driver::protocol::report::Check> = failed(&report);
            assert!(
                refused
                    .iter()
                    .all(|check| check.name.contains("touch") || check.name.contains("pen")),
                "{name}: only the touch and pen checks cannot be verified: {refused:#?}"
            );
            assert!(
                report
                    .cannot_verify()
                    .contains(&"os_input_device".to_owned()),
                "{:?}",
                report.cannot_verify()
            );
        }
    }
}

/// Another client moving the pointer during an OS run ends it `cannot_verify`, with the button
/// the lane held released: the app's journal ends the press.
#[test]
fn a_foreign_motion_mid_run_ends_it_and_releases_its_button() {
    let Some(desktop) = Desktop::start() else {
        return;
    };
    let mut driver = desktop
        .session("controls")
        .with_input_policy(InputPolicy::require(InputPath::Os));
    shown(&mut driver);
    let pad = scenarios::point_of(&mut driver, "pad").expect("the pad shows");
    let held = ActionSequence::new(vec![InputSource::Pointer {
        id: "mouse".to_owned(),
        device: PointerDevice::Mouse,
        actions: vec![
            PointerAction::Move {
                to: pad,
                duration_ms: 0,
                pressure: None,
            },
            PointerAction::Down {
                button: PointerButton::Primary,
                pressure: None,
            },
            PointerAction::Pause { duration_ms: 2_000 },
            PointerAction::Up {
                button: PointerButton::Primary,
            },
        ],
    }]);
    // The rest of the desktop lives to the end of the test.
    let display = desktop.display;
    let intruder = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(500));
        foreign_motion_on(&display);
    });
    let mut window = driver.main_window().expect("a window");
    let outcome = window.perform(held);
    intruder.join().expect("the intruder moved the pointer");
    assert!(
        matches!(&outcome, Err(Error::PartlySent { first, .. }) if matches!(**first, Error::InterruptedByUser { .. })),
        "the run ended on the foreign motion: {outcome:?}"
    );
    let journal = window.journal().expect("the journal");
    let mouse: Vec<InputKind> = journal
        .entries
        .iter()
        .filter(|entry| entry.device == DeviceClass::Mouse)
        .map(|entry| entry.kind)
        .filter(|kind| {
            matches!(
                kind,
                InputKind::PointerDown | InputKind::PointerUp | InputKind::PointerCancel
            )
        })
        .collect();
    assert_eq!(mouse.first(), Some(&InputKind::PointerDown), "{mouse:?}");
    assert!(
        matches!(
            mouse.last(),
            Some(InputKind::PointerUp | InputKind::PointerCancel)
        ),
        "the button was released: {mouse:?}"
    );
}

/// A launched app ends with its session, and lives as long as the session even when the thread
/// that launched it ended first: what ends it with the driver is tied to the driver's process, not
/// to a thread.
#[test]
fn a_launched_app_lives_as_long_as_its_session_whatever_thread_launched_it() {
    let Some(desktop) = Desktop::start() else {
        return;
    };
    let launch = desktop.app("controls");
    let driver = std::thread::spawn(move || Driver::launch(launch).expect("the app starts"))
        .join()
        .expect("the launching thread ended");
    let pid = driver.app_pid().expect("a process");
    std::thread::sleep(Duration::from_millis(500));
    let alive = |pid: u32| Path::new(&format!("/proc/{pid}")).exists() && !zombie(pid);
    assert!(
        alive(pid),
        "process {pid} died with the thread that launched it"
    );
    drop(driver);
    let deadline = Instant::now() + Duration::from_secs(10);
    while alive(pid) {
        assert!(
            Instant::now() < deadline,
            "process {pid} outlived its session"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Whether `pid` is a zombie, ended and not yet reaped.
fn zombie(pid: u32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .ok()
        .and_then(|stat| {
            stat.rsplit_once(')')
                .and_then(|(_, rest)| rest.split_whitespace().next().map(|state| state == "Z"))
        })
        .unwrap_or(true)
}

/// The lane as it stands between a sequence's move to the scenario app's pad and its press there:
/// the pointer on the pad, the app holding the keyboard.
struct OnThePad {
    driver: Driver,
    lane: flui_driver::lane::x11::X11Lane,
    at: DevicePoint,
    // The desktop outlives the app and the lane on it.
    desktop: Desktop,
}

impl OnThePad {
    fn start() -> Option<Self> {
        let desktop = Desktop::start()?;
        let mut driver = desktop.session("controls");
        shown(&mut driver);
        let pad = scenarios::point_of(&mut driver, "pad").expect("the pad shows");
        let placement = driver
            .main_window()
            .and_then(|mut window| window.placement())
            .expect("a placement");
        let mut lane = desktop.lane(driver.app_pid().expect("a launched app has a process"));
        // The app answers before the server shows its window, which the lane alone does not wait for.
        let deadline = Instant::now() + Duration::from_secs(10);
        let geometry = loop {
            match lane.locate_window(&placement) {
                Err(Error::NotFound { .. }) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(20));
                }
                located => break located.expect("the window is found"),
            }
        };
        let at = flui_driver::coordinates::to_device(&geometry, pad).expect("the pad is inside");
        lane.guard()
            .expect("the lane has a guard")
            .arm()
            .expect("the guard watches");
        lane.send(&OsEvent::PointerMove {
            pointer: "mouse".to_owned(),
            device: PointerDevice::Mouse,
            to: at,
        })
        .expect("the pointer moves to the pad");
        give_keyboard(&desktop.display);
        Some(Self {
            driver,
            lane,
            at,
            desktop,
        })
    }

    fn press(&mut self) -> flui_driver::Result<()> {
        let (pointer, device, at) = ("mouse".to_owned(), PointerDevice::Mouse, self.at);
        self.lane.send(&OsEvent::PointerDown {
            pointer,
            device,
            button: PointerButton::Primary,
            at,
        })
    }

    fn release(&mut self) -> flui_driver::Result<()> {
        let (pointer, device, at) = ("mouse".to_owned(), PointerDevice::Mouse, self.at);
        self.lane.send(&OsEvent::PointerUp {
            pointer,
            device,
            button: PointerButton::Primary,
            at,
        })
    }

    /// Turn the wheel down over the pad by `clicks`.
    fn turn(&mut self, clicks: i32) -> flui_driver::Result<()> {
        self.lane.send(&OsEvent::Scroll {
            at: self.at,
            delta_x: 0,
            delta_y: clicks * WHEEL_STEP,
        })
    }

    fn pad_shows(&mut self, name: &str) {
        let mut window = self.driver.main_window().expect("a window");
        expect(window.locate(Locator::identifier("pad")))
            .to_have_name(name)
            .unwrap_or_else(|error| panic!("{name}: {error:?}"));
    }
}

/// A window of another client over the pad, on a connection of its own that hears what presses it.
struct Cover {
    server: x11rb::rust_connection::RustConnection,
    root: u32,
    window: u32,
}

impl Cover {
    /// The window, not shown yet.
    fn over(display: &str, at: DevicePoint) -> Self {
        use x11rb::connection::Connection as _;
        use x11rb::protocol::xproto::{
            ConnectionExt as _, CreateWindowAux, EventMask, WindowClass,
        };
        let (server, screen) = x11rb::rust_connection::RustConnection::connect(Some(display))
            .expect("the X server answers");
        let (root, depth) = {
            let root = &server.setup().roots[screen];
            (root.root, root.root_depth)
        };
        let window = server.generate_id().expect("an id");
        server
            .create_window(
                depth,
                window,
                root,
                i16::try_from(at.x - 20).expect("on the screen"),
                i16::try_from(at.y - 20).expect("on the screen"),
                40,
                40,
                0,
                WindowClass::INPUT_OUTPUT,
                0,
                &CreateWindowAux::new()
                    .override_redirect(1)
                    .event_mask(EventMask::BUTTON_PRESS),
            )
            .expect("request");
        let cover = Self {
            server,
            root,
            window,
        };
        cover.answered();
        cover
    }

    fn show(&self) {
        use x11rb::protocol::xproto::ConnectionExt as _;
        self.server.map_window(self.window).expect("request");
        self.answered();
    }

    /// Shows itself once a button of any device goes down, within ten seconds.
    fn show_at_a_press(&self) {
        use x11rb::connection::Connection as _;
        use x11rb::protocol::Event;
        use x11rb::protocol::xinput::{self, ConnectionExt as _, XIEventMask};
        self.server
            .xinput_xi_query_version(2, 2)
            .expect("request")
            .reply()
            .expect("XInput 2");
        self.server
            .xinput_xi_select_events(
                self.root,
                &[xinput::EventMask {
                    deviceid: u16::from(xinput::Device::ALL_MASTER),
                    mask: vec![XIEventMask::RAW_BUTTON_PRESS],
                }],
            )
            .expect("request");
        self.answered();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while std::time::Instant::now() < deadline {
            match self.server.poll_for_event().expect("the connection holds") {
                Some(Event::XinputRawButtonPress(_)) => return self.show(),
                Some(_) => {}
                None => std::thread::sleep(Duration::from_millis(1)),
            }
        }
    }

    /// The presses it took.
    fn presses(&self) -> usize {
        use x11rb::connection::Connection as _;
        use x11rb::protocol::Event;
        self.answered();
        std::iter::from_fn(|| self.server.poll_for_event().expect("the connection holds"))
            .filter(|event| matches!(event, Event::ButtonPress(_)))
            .count()
    }

    fn answered(&self) {
        use x11rb::protocol::xproto::ConnectionExt as _;
        self.server
            .get_input_focus()
            .expect("request")
            .reply()
            .expect("a round trip");
    }
}

/// A window that came over the point after the pointer moved there takes neither a press nor a turn
/// of the wheel: the lane reads what is under the pointer again before each button goes down, for
/// the server presses there whatever window the lane means.
#[test]
fn a_window_that_came_over_the_point_takes_no_press_and_no_turn_of_the_wheel() {
    let Some(mut pad) = OnThePad::start() else {
        return;
    };
    let cover = Cover::over(&pad.desktop.display, pad.at);
    cover.show();
    let pressed = pad.press();
    let turned = pad.turn(1);
    for refused in [pressed, turned] {
        assert!(
            matches!(refused, Err(Error::OutsideTarget { .. })),
            "{refused:?}"
        );
    }
    pad.lane.release_all().expect("nothing is held");
    assert_eq!(cover.presses(), 0, "the window over the pad was pressed");
}

/// A window that opens during a long turn of the wheel ends it: the checks of a press precede each
/// click. The click that was past its checks as the window opened may still land on it, for no
/// client can hold the stacking still.
#[test]
fn a_window_that_opens_during_a_turn_of_the_wheel_ends_it() {
    let Some(mut pad) = OnThePad::start() else {
        return;
    };
    let cover = Cover::over(&pad.desktop.display, pad.at);
    let (turned, pressed) = std::thread::scope(|scope| {
        let covering = scope.spawn(|| {
            cover.show_at_a_press();
            cover
        });
        let turned = pad.turn(500);
        pad.lane.release_all().expect("nothing is held");
        (turned, covering.join().expect("the cover shows").presses())
    });
    assert!(
        matches!(turned, Err(Error::OutsideTarget { .. })),
        "{turned:?}"
    );
    assert!(
        pressed <= 1,
        "{pressed} clicks reached the window over the pad"
    );
}

/// A press and its release act at the point the sequence put the pointer at, though a turn of the
/// wheel elsewhere or a warp by the app moved the server's one pointer in between.
#[test]
fn a_press_acts_at_its_point_whatever_moved_the_pointer_since() {
    use x11rb::connection::Connection as _;
    use x11rb::protocol::xproto::ConnectionExt as _;
    let Some(mut pad) = OnThePad::start() else {
        return;
    };
    let elsewhere = OsEvent::Scroll {
        at: DevicePoint::new(pad.at.x, pad.at.y - 80),
        delta_x: 0,
        delta_y: 40,
    };
    pad.lane.send(&elsewhere).expect("the wheel turned");
    pad.press().expect("the pad is pressed");
    pad.release().expect("the pad is released");
    pad.pad_shows("Pad: 1");

    let (server, screen) =
        x11rb::rust_connection::RustConnection::connect(Some(&pad.desktop.display))
            .expect("the X server answers");
    let root = server.setup().roots[screen].root;
    let pointer = || {
        let reply = server
            .query_pointer(root)
            .expect("request")
            .reply()
            .expect("where the pointer is");
        DevicePoint::new(i32::from(reply.root_x), i32::from(reply.root_y))
    };
    pad.press().expect("the pad is pressed again");
    server
        .warp_pointer(x11rb::NONE, root, 0, 0, 0, 0, 3, 3)
        .expect("request");
    assert_eq!(pointer(), DevicePoint::new(3, 3), "the pointer was warped");
    pad.release().expect("the pad is released");
    assert_eq!(pointer(), pad.at, "the release acts at its point");
}

/// The app hears the end of a press whatever came over it: a window that covers the point and
/// takes the keyboard does not hold the release back.
#[test]
fn a_release_is_sent_under_a_window_that_took_the_keyboard() {
    use x11rb::protocol::xproto::{ConnectionExt as _, InputFocus};
    let Some(mut pad) = OnThePad::start() else {
        return;
    };
    let cover = Cover::over(&pad.desktop.display, pad.at);
    pad.press().expect("the pad is pressed");
    cover.show();
    cover
        .server
        .set_input_focus(InputFocus::POINTER_ROOT, cover.window, x11rb::CURRENT_TIME)
        .expect("request");
    cover.answered();
    pad.release().expect("the release is sent");
    pad.pad_shows("Pad: 1");
}

/// A person who moves the mouse between the lane's move and its press is not fought for the
/// pointer: the press is not sent and the run ends as theirs.
#[test]
fn a_person_who_moves_the_mouse_before_a_press_ends_the_run() {
    let Some(mut pad) = OnThePad::start() else {
        return;
    };
    foreign_motion_on(&pad.desktop.display);
    let refused = pad.press();
    assert!(
        matches!(refused, Err(Error::InterruptedByUser { .. })),
        "{refused:?}"
    );
    pad.pad_shows("Pad: 0");
}

/// A window that moved after the lane located it is not pressed at a point computed for its old
/// place, where another control may be by now.
#[test]
fn a_window_that_moved_since_it_was_located_is_not_pressed() {
    use x11rb::protocol::xproto::{ConfigureWindowAux, ConnectionExt as _};
    let Some(mut pad) = OnThePad::start() else {
        return;
    };
    let (server, screen) =
        x11rb::rust_connection::RustConnection::connect(Some(&pad.desktop.display))
            .expect("the X server answers");
    let app = app_window(&server, screen);
    server
        .configure_window(app, &ConfigureWindowAux::new().x(9).y(0))
        .expect("request");
    server
        .get_input_focus()
        .expect("request")
        .reply()
        .expect("a round trip");
    let refused = pad.press();
    assert!(matches!(refused, Err(Error::Busy { .. })), "{refused:?}");
    pad.pad_shows("Pad: 0");
}

/// A second press of a key that is down reaches the app as the repeat of the key held: the server drops such a
/// press, so the lane waits for the repeat of its own.
#[test]
fn a_second_press_of_a_held_key_reaches_the_app_as_a_repeat() {
    let Some(desktop) = Desktop::start() else {
        return;
    };
    let mut driver = desktop
        .session("controls")
        .with_input_policy(InputPolicy::require(InputPath::Os));
    shown(&mut driver);
    let journal = |driver: &mut Driver| {
        let mut window = driver.main_window().expect("a window");
        window.journal().expect("the journal").entries
    };
    let since = journal(&mut driver).last().map_or(0, |entry| entry.seq);
    let key = || "j".to_owned();
    driver
        .main_window()
        .expect("a window")
        .perform(ActionSequence::new(vec![InputSource::Keys {
            id: "test.held".to_owned(),
            actions: vec![
                KeyAction::Down { key: key() },
                KeyAction::Down { key: key() },
                KeyAction::Down { key: key() },
                KeyAction::Up { key: key() },
            ],
        }]))
        .expect("the keys are sent");
    let count = |kind| {
        let entries = journal(&mut driver);
        let mut told = entries.iter().filter(|entry| entry.seq > since);
        told.by_ref().filter(|entry| entry.kind == kind).count()
    };
    let [downs, ups] = [InputKind::KeyDown, InputKind::KeyUp].map(count);
    assert!(downs >= 3, "a press and its two repeats, not {downs}");
    assert_eq!(ups, 1);
}

/// A repeat goes to the window that has the keyboard when it comes, so one that another window took meanwhile is
/// refused and not said to have reached the app.
#[test]
fn a_repeat_awaited_while_another_window_takes_the_keyboard_is_refused() {
    use x11rb::protocol::xproto::{ConnectionExt as _, InputFocus};
    let Some(mut pad) = OnThePad::start() else {
        return;
    };
    let cover = Cover::over(&pad.desktop.display, pad.at);
    let down = OsEvent::KeyDown("j".to_owned());
    pad.lane.send(&down).expect("the key goes down");
    // The server's first repeat comes 660 ms after the press.
    let taker = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(150));
        cover.show();
        cover
            .server
            .set_input_focus(InputFocus::POINTER_ROOT, cover.window, x11rb::CURRENT_TIME)
            .expect("request");
        cover.answered();
        cover
    });
    let mut delivered = Delivered::default();
    let refused = pad.lane.send_counted(&down, &mut delivered);
    let _cover = taker.join().expect("the other window took the keyboard");
    assert!(
        matches!(refused, Err(Error::NotForeground { .. })),
        "{refused:?}"
    );
    assert!(delivered.effect(1).is_none(), "nothing reached the app");
    pad.lane.release_all().expect("the key is released");
}
