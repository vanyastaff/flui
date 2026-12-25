//! The Windows lane against a real app in a real window: the scenario app (`examples/
//! scenario_app.rs`) launched in its kill-on-close job, read through UI Automation, captured
//! through Windows Graphics Capture, and driven through the OS lane.
//!
//! nextest starts each test on a desktop of its own (`docs/testing.md`, "The Windows test
//! desktop"): windows, UI Automation, hooks and the compositor work there, and no injected input
//! does, since only the desktop that takes the user's input takes it. The lane reads that and
//! sends nothing there: a run through it is `cannot_verify`. Run by hand on the input desktop
//! (`FLUI_TEST_VISIBLE_DESKTOP=1`) the same tests send real input and must pass, as the nightly
//! `nvda` job runs them on a machine without a user (`.github/workflows/nightly-platforms.yml`).
//! `FLUI_REQUIRE_INPUT_DESKTOP=1` makes a run off the input desktop fail instead of reporting
//! `CANNOT_VERIFY`.
//!
//! A test that opens a window, installs the hooks, starts a job or sends input first asks
//! [`private_desktop::require`], which fails a run that is not on a desktop of its own without
//! `FLUI_TEST_VISIBLE_DESKTOP=1`: libtest (`cargo test`, cargo-gamma) starts a test on the
//! person's desktop, where these tests would open windows over their work. The `LiveDesktop` it
//! returns is a parameter of `session`, `live_guard`, `live_job` and `foreign_mouse_move`, so
//! those do not compile without the check; cargo-gamma skips this module (`gamma.toml`).

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use flui_driver::coordinates::DevicePoint;
use flui_driver::lane::windows::job::KillOnCloseJob;
use flui_driver::lane::windows::{
    STOPPED_WATCHING, WindowsGuard, WindowsLane, desktop_takes_input,
};
use flui_driver::lane::{ActivityGuard, Lane};
use flui_driver::os_input::OsDevice;
use flui_driver::protocol::input::{DeviceClass, InputKind, PointerButton, PointerDevice};
use flui_driver::protocol::report::Report;
use flui_driver::protocol::verdict::Verdict;
use flui_driver::protocol::wire::Role;
use flui_driver::steps::OsEvent;
use flui_driver::{Driver, Error, InputPath, InputPolicy, Launch, Locator};
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, GetForegroundWindow, IsWindowVisible, SetForegroundWindow,
};

use crate::private_desktop::{self, LiveDesktop};
use crate::scenarios::{self, certify};
use crate::trees::find;
use crate::waits::{shows, started};
use flui_testing::scenario::matcher::name;

/// The scenario app `app`, built from this crate's example in its debug profile, which carries
/// the agent. A build queued behind the other tests' cargo locks fails the test as a timeout
/// naming the build, well inside nextest's own limit.
fn scenario_app(app: &str) -> Launch {
    Launch::cargo_example("scenario_app")
        .package("flui-driver")
        .build_wait(Duration::from_secs(300))
        .env("FLUI_DRIVER_SCENARIO_APP", app)
        .connect_wait(Duration::from_secs(60))
}

/// A session of the scenario app `app` with the Windows lane attached, its OS-input lock in
/// `dir`, once the app shows its window.
pub fn session(_live: &LiveDesktop, app: &str, dir: &tempfile::TempDir) -> Driver {
    let mut driver = Driver::launch(scenario_app(app)).expect("the scenario app starts");
    // The first frame shows the window: 2.5 s on a runner, whose processor compiles its shaders.
    driver.set_timeout(Duration::from_secs(15));
    driver.main_window().expect("the app shows its window");
    in_the_corner(the_scenario_window());
    let pid = driver.app_pid().expect("a launched app has a process");
    driver
        .with_os_input_lock(dir.path().join("os-input.lock"))
        .with_lane(
            WindowsLane::try_new(pid, flui_driver::Isolation::Shared)
                .expect("the lane runs on the shared desktop"),
        )
        .expect("the lane starts")
}

/// Puts `window` in the corner of the desktop. Windows gives each new window a place further down, where
/// the taskbar of a small screen covers what these tests press.
fn in_the_corner(window: HWND) {
    use windows::Win32::UI::WindowsAndMessaging::{
        SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SetWindowPos,
    };
    let moved = SWP_NOACTIVATE | SWP_NOSIZE | SWP_NOZORDER;
    #[expect(unsafe_code, reason = "moves the app's window")]
    // SAFETY: the app's window, which lives while its driver does.
    unsafe { SetWindowPos(window, None, 0, 0, 0, 0, moved) }.expect("the window moves");
}

/// A control the scenario app `app` shows as soon as it is up.
fn first_control(app: &str) -> &'static str {
    match app {
        "notes" => "note",
        "keys" => "before",
        _ => "like",
    }
}

/// A guard, on a desktop these tests may use: its hooks and raw-input window go on the calling
/// thread's desktop.
fn live_guard(_live: &LiveDesktop) -> WindowsGuard {
    WindowsGuard::new()
}

/// A kill-on-close job, on a desktop these tests may use: what runs in it may show a window.
pub fn live_job(_live: &LiveDesktop) -> KillOnCloseJob {
    KillOnCloseJob::try_new().expect("a job")
}

/// Gives the app's window the keyboard once it shows the control `identifier`, as a person does
/// who finds another window in front: with a press on its title.
///
/// Windows lets a program take the front for itself only until something is typed, and then for
/// minutes to none but the one that had the input. A run that types leaves the next one so.
pub fn give_keyboard(live: &LiveDesktop, driver: &mut Driver, identifier: &str) {
    started(driver, Locator::identifier(identifier));
    let window = the_scenario_window();
    #[expect(unsafe_code, reason = "asks for the window's turn")]
    // SAFETY: the handle of a window, or of one that is gone, which the call refuses.
    let _ = unsafe { SetForegroundWindow(window) };
    if comes_to_the_front(window, Duration::from_millis(500)).is_ok() {
        return;
    }
    press_title(live, window);
    if let Err(front) = comes_to_the_front(window, Duration::from_secs(5)) {
        panic!("Windows leaves another window in front: {front:?}");
    }
}

/// The scenario app's window, once it is on the screen: its first frame shows it, and Windows
/// gives the front to a hidden window too.
fn the_scenario_window() -> HWND {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        #[expect(
            unsafe_code,
            reason = "finds the app's window and reads whether it is shown"
        )]
        // SAFETY: a title that names a literal, and then the handle found.
        let (window, shown) = unsafe {
            let window = FindWindowW(None, windows::core::w!("flui-driver scenario"))
                .expect("the scenario app's window");
            (window, IsWindowVisible(window).as_bool())
        };
        if shown {
            return window;
        }
        assert!(
            Instant::now() < deadline,
            "the scenario app shows no window"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Waits for `window` to be in front, or gives the title of the one that is once `within` passed.
fn comes_to_the_front(window: HWND, within: Duration) -> Result<(), String> {
    let deadline = Instant::now() + within;
    loop {
        #[expect(unsafe_code, reason = "reads which window is in front")]
        // SAFETY: no arguments.
        let front = unsafe { GetForegroundWindow() };
        if front == window {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(title(front));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// One press on the title of `window`, raised above the others for it. A second one close behind
/// would be a double press, which fills the screen with the window.
fn press_title(_live: &LiveDesktop, window: HWND) {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        INPUT, INPUT_0, INPUT_MOUSE, MOUSE_EVENT_FLAGS, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP,
        MOUSEINPUT, SendInput,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GA_ROOT, GetAncestor, GetSystemMetrics, GetWindowRect, HWND_NOTOPMOST, HWND_TOPMOST,
        SM_CXPADDEDBORDER, SM_CYCAPTION, SM_CYSIZEFRAME, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
        SetCursorPos, SetWindowPos, WindowFromPoint,
    };
    let button = |flags: MOUSE_EVENT_FLAGS| INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dwFlags: flags,
                ..Default::default()
            },
        },
    };
    let press = [button(MOUSEEVENTF_LEFTDOWN), button(MOUSEEVENTF_LEFTUP)];
    let in_place = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
    #[expect(unsafe_code, reason = "raises the app's window and presses its title")]
    // SAFETY: the app's window, which lives while its driver does, a rect that outlives the call
    // that fills it, and fully initialized inputs with the size of one.
    unsafe {
        let mut rect = RECT::default();
        GetWindowRect(window, &raw mut rect).expect("the window's rect");
        let border = GetSystemMetrics(SM_CYSIZEFRAME) + GetSystemMetrics(SM_CXPADDEDBORDER);
        let point = POINT {
            x: rect.left + (rect.right - rect.left) / 2,
            y: rect.top + border + GetSystemMetrics(SM_CYCAPTION) / 2,
        };
        SetWindowPos(window, Some(HWND_TOPMOST), 0, 0, 0, 0, in_place).expect("it is raised");
        assert_eq!(
            GetAncestor(WindowFromPoint(point), GA_ROOT),
            window,
            "the press would land in another window"
        );
        SetCursorPos(point.x, point.y).expect("the pointer moves to the title");
        let sent = SendInput(&press, i32::try_from(size_of::<INPUT>()).expect("small"));
        assert_eq!(sent, 2, "the press went out");
        SetWindowPos(window, Some(HWND_NOTOPMOST), 0, 0, 0, 0, in_place)
            .expect("it is a window among others again");
    }
}

/// The title of `window`, for a person to know it by.
fn title(window: HWND) -> String {
    let mut text = [0_u16; 256];
    #[expect(unsafe_code, reason = "reads a window's title")]
    // SAFETY: a window handle, which may be stale, and a buffer that outlives the call.
    let length =
        unsafe { windows::Win32::UI::WindowsAndMessaging::GetWindowTextW(window, &mut text) };
    String::from_utf16_lossy(&text[..usize::try_from(length).unwrap_or(0)])
}

/// Whether this test runs where injected input goes; off it, the run reports `CANNOT_VERIFY`, or
/// fails under `FLUI_REQUIRE_INPUT_DESKTOP=1`.
pub fn input_desktop_for(what: &str) -> bool {
    if desktop_takes_input() {
        return true;
    }
    assert!(
        std::env::var_os("FLUI_REQUIRE_INPUT_DESKTOP").is_none_or(|required| required != "1"),
        "{what} needs the desktop that takes the user's input (FLUI_REQUIRE_INPUT_DESKTOP=1)"
    );
    eprintln!("CANNOT_VERIFY {what}: it needs the desktop that takes the user's input");
    false
}

#[test]
fn ui_automation_reads_and_invokes_the_app_as_a_screen_reader_does() {
    let live = private_desktop::require();
    let dir = tempfile::tempdir().expect("a temporary directory");
    let mut driver = session(&live, "controls", &dir);
    started(&mut driver, Locator::identifier("like"));
    let mut window = driver.main_window().expect("a window");
    let tree = window.os_tree().expect("UI Automation reads the window");
    let like = find(&tree, "like").expect("UI Automation shows like");
    assert_eq!(like.role, Role::Button, "{like:?}");
    assert_eq!(like.name.as_deref(), Some("Like"));
    assert_eq!(
        like.automation_id.as_deref(),
        Some("like"),
        "the identifier is the AutomationId"
    );
    assert!(like.rect.is_some(), "UI Automation places it on screen");
    let projection = window.compare_projection().expect("both trees read");
    assert!(
        projection.is_equal(),
        "the OS shows what the app published: {:#?}\napp:\n{}\nos:\n{}",
        projection.differences(),
        projection.app,
        projection.os
    );
    window
        .os_invoke("like")
        .expect("UI Automation invokes like");
    shows(&mut driver, Locator::identifier("likes"), name("Likes: 1"));
    assert!(matches!(
        driver
            .main_window()
            .expect("a window")
            .os_invoke("nothing-here"),
        Err(Error::NotFound { .. })
    ));
}

#[test]
fn every_role_reads_back_as_its_control_type_through_ui_automation() {
    let live = private_desktop::require();
    let dir = tempfile::tempdir().expect("a temporary directory");
    let mut driver = session(&live, "roles", &dir);
    started(&mut driver, Locator::named("button fixture"));
    let mut report = Report::new();
    driver.run_scenario(&mut report, "roles", scenarios::roles);
    assert_eq!(
        report.verdict(),
        Verdict::Pass,
        "{:#?}",
        report
            .checks()
            .iter()
            .filter(|check| check.outcome.verdict() != Verdict::Pass)
            .collect::<Vec<_>>()
    );
}

#[test]
fn the_compositor_captures_the_apps_window_alone() {
    let live = private_desktop::require();
    let dir = tempfile::tempdir().expect("a temporary directory");
    let mut driver = session(&live, "controls", &dir);
    started(&mut driver, Locator::identifier("like"));
    let mut window = driver.main_window().expect("a window");
    let placement = window.placement().expect("a placement");
    let captured = window
        .capture(flui_driver::pixels::CaptureSource::Os)
        .map(|capture| capture.image().clone());
    // The compositor gives a window on a desktop it does not show no area: such a host cannot
    // make the capture, and says so.
    if !input_desktop_for("the_compositor_captures_the_apps_window_alone") {
        let error = captured.expect_err("a window the compositor does not show has no capture");
        assert!(error.is_cannot_verify(), "{error:?}");
        return;
    }
    let capture = captured.expect("the compositor captures the window");
    let device = |logical: f64| (logical * placement.scale).round() as u32;
    assert_eq!(
        (capture.width(), capture.height()),
        (device(placement.size.width), device(placement.size.height)),
        "the capture is the window's surface, at its scale"
    );
    let first = capture.pixel(0, 0).expect("a first pixel");
    let differs = (0..capture.height())
        .step_by(4)
        .flat_map(|y| (0..capture.width()).step_by(4).map(move |x| (x, y)))
        .any(|(x, y)| capture.pixel(x, y) != Some(first));
    assert!(differs, "the app drew its controls, not one flat colour");
}

#[test]
fn the_guard_watches_and_stops_on_a_desktop_of_its_own() {
    let live = private_desktop::require();
    let mut guard = live_guard(&live);
    guard
        .arm()
        .expect("the hooks and the raw-input window install");
    assert_eq!(guard.foreign_input(), None, "nobody touched this desktop");
    guard.disarm();
    guard.arm().expect("a guard arms again after it disarmed");
    guard.disarm();
}

/// The lane's own check, before a sequence's first event, refuses typed text whose Tab under a
/// held Alt is the task switcher: it reads the plan the lane sends, text included.
#[test]
fn the_lanes_check_refuses_typed_text_that_completes_a_shell_hotkey() {
    let mut lane = WindowsLane::for_process(std::process::id());
    let alt_tab = [
        OsEvent::KeyDown("Alt".into()),
        OsEvent::Text("\t".into()),
        OsEvent::KeyUp("Alt".into()),
    ];
    let refused = lane.check(&alt_tab);
    assert!(
        matches!(
            &refused,
            Err(Error::NotSupported { capability: Some(capability), .. })
                if capability == "os_shell_hotkey"
        ),
        "{refused:?}"
    );
    let plain = [
        OsEvent::KeyDown("Alt".into()),
        OsEvent::Text("plain".into()),
        OsEvent::KeyUp("Alt".into()),
    ];
    assert!(lane.check(&plain).is_ok());
}

/// The lane's check lets the app have the chords the shell would take only on a release, which
/// the lane masks: five Shift-clicks, Control+Shift+click, a sequence that ends with Control+Shift
/// held; the presses the shell takes are still refused.
#[test]
fn the_lanes_check_allows_chords_whose_release_is_masked() {
    let mut lane = WindowsLane::for_process(std::process::id());
    let click = || {
        let button = |pressed: bool| {
            let at = DevicePoint::new(10, 10);
            let (pointer, device, button) = (
                "mouse".to_owned(),
                PointerDevice::Mouse,
                PointerButton::Primary,
            );
            if pressed {
                OsEvent::PointerDown {
                    pointer,
                    device,
                    button,
                    at,
                }
            } else {
                OsEvent::PointerUp {
                    pointer,
                    device,
                    button,
                    at,
                }
            }
        };
        [button(true), button(false)]
    };
    let key = |name: &str, pressed: bool| {
        if pressed {
            OsEvent::KeyDown(name.into())
        } else {
            OsEvent::KeyUp(name.into())
        }
    };
    let shift_click = || {
        let mut events = vec![key("Shift", true)];
        events.extend(click());
        events.push(key("Shift", false));
        events
    };
    let five_shift_clicks: Vec<OsEvent> = (0..5).flat_map(|_| shift_click()).collect();
    let mut control_shift_click = vec![key("Control", true), key("Shift", true)];
    control_shift_click.extend(click());
    control_shift_click.extend([key("Shift", false), key("Control", false)]);
    let left_held = [key("Control", true), key("Shift", true)];
    for (case, events) in [
        ("five Shift-clicks", five_shift_clicks.as_slice()),
        ("Control+Shift+click", control_shift_click.as_slice()),
        ("Control+Shift left held", left_held.as_slice()),
    ] {
        let checked = lane.check(events);
        assert!(checked.is_ok(), "{case}: {checked:?}");
    }
    for refused in [
        vec![key("Alt", true), key("Tab", true)],
        vec![key("Meta", true)],
        vec![
            key("Control", true),
            key("Shift", true),
            key("Escape", true),
        ],
    ] {
        let checked = lane.check(&refused);
        assert!(
            matches!(
                &checked,
                Err(Error::NotSupported { capability: Some(capability), .. })
                    if capability == "os_shell_hotkey"
            ),
            "{refused:?}: {checked:?}"
        );
    }
}

/// A guard whose watcher is gone while armed can no longer tell the person's input from the
/// lane's: it says so, which ends the run as the person's input does, never as unguarded.
#[test]
fn a_guard_whose_watcher_died_ends_the_run() {
    let live = private_desktop::require();
    let mut guard = live_guard(&live);
    guard.arm().expect("the guard watches");
    assert!(
        flui_driver::testing::end_guard_watcher(&guard),
        "the watcher was there to end"
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    let reported = loop {
        if let Some(foreign) = guard.foreign_input() {
            break Some(foreign);
        }
        if Instant::now() >= deadline {
            break None;
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    assert_eq!(
        reported.map(|foreign| foreign.description),
        Some(STOPPED_WATCHING.to_owned())
    );
    guard.disarm();
}

/// A launched process joins its job before its first instruction: it starts suspended, runs
/// nothing until resumed, and then runs.
#[test]
fn a_process_joins_its_job_before_it_runs() {
    let live = private_desktop::require();
    let job = live_job(&live);
    let mut command = Command::new("cmd");
    command
        .args(["/c", "exit", "7"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut suspended = job
        .spawn_suspended(&mut command)
        .expect("started suspended");
    std::thread::sleep(Duration::from_millis(300));
    assert!(
        suspended.try_wait().expect("a status").is_none(),
        "a suspended process has not run"
    );
    let mut child = suspended.resume().expect("resumed");
    let status = child.wait().expect("it ran");
    assert_eq!(status.code(), Some(7));
}

#[test]
fn a_job_ends_its_processes_when_it_closes() {
    let live = private_desktop::require();
    let job = live_job(&live);
    let mut command = Command::new("cmd");
    command
        .args(["/c", "ping", "-n", "60", "127.0.0.1"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut child = job
        .spawn_suspended(&mut command)
        .expect("a child that would run a minute, in the job")
        .resume()
        .expect("resumed");
    assert!(child.try_wait().expect("a status").is_none(), "it runs");
    drop(job);
    let deadline = Instant::now() + Duration::from_secs(10);
    let ended = loop {
        if let Some(status) = child.try_wait().expect("a status") {
            break Some(status);
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            break None;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    assert!(ended.is_some(), "closing the job ended the child");
}

#[test]
fn a_launched_app_ends_with_its_session() {
    let live = private_desktop::require();
    let dir = tempfile::tempdir().expect("a temporary directory");
    let driver = session(&live, "controls", &dir);
    let pid = driver.app_pid().expect("a process");
    drop(driver);
    let gone = Command::new("tasklist")
        .args(["/FI", &format!("PID eq {pid}"), "/NH"])
        .output()
        .expect("tasklist runs");
    let listing = String::from_utf8_lossy(&gone.stdout);
    assert!(
        !listing.contains(&pid.to_string()),
        "process {pid} outlived its session: {listing}"
    );
}

/// The conformance scenario, which the headless target runs in CI
/// (`scenarios::the_conformance_scenario_passes_on_the_headless_target`), here through the OS
/// lane, as its certification run.
#[test]
fn the_conformance_scenario_runs_through_the_os_lane() {
    let live = private_desktop::require();
    let dir = tempfile::tempdir().expect("a temporary directory");
    let mut driver = session(&live, "controls", &dir);
    started(&mut driver, Locator::identifier("like"));
    let on_input_desktop = input_desktop_for("the_conformance_scenario_runs_through_the_os_lane");
    if on_input_desktop {
        give_keyboard(&live, &mut driver, first_control("controls"));
    }
    certify(&mut driver, "conformance", &[OsDevice::Mouse]);
    let mut report = Report::new();
    driver.run_scenario(&mut report, "conformance", scenarios::conformance);
    assert_eq!(report.lane(), Some("windows"));
    assert!(
        !report.announcements().is_empty(),
        "an OS run is announced before its first event"
    );
    if !on_input_desktop {
        assert_eq!(report.verdict(), Verdict::CannotVerify, "{report:#?}");
        assert!(
            report.cannot_verify().contains(&"windows_lane".to_owned()),
            "off the input desktop the lane is one the host cannot run: {:?}",
            report.cannot_verify()
        );
        return;
    }
    assert_eq!(report.verdict(), Verdict::Pass, "{report:#?}");
}

/// The certification runs of the device checks, through the OS lane: passing on the input
/// desktop; off it the scenarios that send OS input are `cannot_verify` without being launched,
/// and the accessibility scenario, which sends none, still runs and passes.
#[test]
fn the_device_check_scenarios_run_through_the_os_lane() {
    let live = private_desktop::require();
    type ScenarioFn = fn(&mut Driver, &mut Report) -> flui_driver::Result<()>;
    // A row: the scenario, its app, what it takes, and whether it sends OS input at all (the
    // accessibility scenario acts through UI Automation and the agent alone, so it passes off the
    // input desktop too).
    let rows: [(&str, &str, ScenarioFn, &[OsDevice], bool); 5] = [
        (
            "windows-gallery",
            "controls",
            scenarios::gallery,
            &[OsDevice::Mouse, OsDevice::Keyboard],
            true,
        ),
        (
            "windows-a11y",
            "controls",
            scenarios::accessibility,
            &[],
            false,
        ),
        (
            "windows-input",
            "controls",
            scenarios::input,
            &[
                OsDevice::Mouse,
                OsDevice::Touch,
                OsDevice::Pen,
                OsDevice::Keyboard,
            ],
            true,
        ),
        (
            "windows-notes",
            "notes",
            scenarios::notes,
            &[OsDevice::Keyboard, OsDevice::Mouse],
            true,
        ),
        (
            "windows-keyboard",
            "keys",
            scenarios::keyboard,
            &[OsDevice::Keyboard],
            true,
        ),
    ];
    let on_input_desktop = input_desktop_for("the_device_check_scenarios_run_through_the_os_lane");
    for (name, app, scenario, devices, sends_input) in rows {
        // Off the input desktop a scenario that sends OS input is `cannot_verify` before it
        // starts: the lane refuses its first event, as the conformance scenario's run above shows
        // naming the lane. Launching its app anyway buys no evidence and costs a build and a
        // window per row.
        if sends_input && !on_input_desktop {
            eprintln!("CANNOT_VERIFY {name}: it sends OS input");
            continue;
        }
        let dir = tempfile::tempdir().expect("a temporary directory");
        let mut driver = session(&live, app, &dir);
        if on_input_desktop && sends_input {
            give_keyboard(&live, &mut driver, first_control(app));
        }
        certify(&mut driver, name, devices);
        let mut report = Report::new();
        driver.run_scenario(&mut report, name, scenario);
        assert_eq!(report.verdict(), Verdict::Pass, "{name}: {report:#?}");
    }
}

/// Moving the mouse during an OS run ends it `cannot_verify` with what the lane pressed
/// released. The foreign move comes from a second `SendInput` caller, which the guard cannot tell
/// from a person's hand: it carries no lane tag.
#[test]
fn a_foreign_mouse_move_mid_run_ends_it_and_releases_its_input() {
    if !input_desktop_for("a_foreign_mouse_move_mid_run_ends_it_and_releases_its_input") {
        return;
    }
    let live = private_desktop::require();
    let dir = tempfile::tempdir().expect("a temporary directory");
    let mut driver =
        session(&live, "controls", &dir).with_input_policy(InputPolicy::require(InputPath::Os));
    started(&mut driver, Locator::identifier("like"));
    give_keyboard(&live, &mut driver, first_control("controls"));
    let intruder = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(1));
        foreign_mouse_move(&live);
    });
    let mut window = driver.main_window().expect("a window");
    let held = window
        .locate(Locator::identifier("pad"))
        .long_press(Some(Duration::from_secs(2)));
    intruder.join().expect("the intruder moved the mouse");
    assert!(
        matches!(&held, Err(Error::PartlySent { first, .. }) if matches!(&**first, Error::InterruptedByUser { event, .. } if event == "a mouse move")),
        "the run ended on the foreign move: {held:?}"
    );
    // The contact the lane put down was lifted: the app's journal ends it.
    let journal = window.journal().expect("the journal");
    let touch: Vec<InputKind> = journal
        .entries
        .iter()
        .filter(|entry| entry.device == DeviceClass::Touch)
        .map(|entry| entry.kind)
        .collect();
    assert_eq!(touch.first(), Some(&InputKind::PointerDown), "{touch:?}");
    assert!(
        matches!(
            touch.last(),
            Some(InputKind::PointerUp | InputKind::PointerCancel)
        ),
        "the contact was released: {touch:?}"
    );
}

/// One relative mouse move through `SendInput`, with no lane tag.
fn foreign_mouse_move(_live: &LiveDesktop) {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_MOVE, MOUSEINPUT, SendInput,
    };
    let input = INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx: 1,
                dy: 0,
                mouseData: 0,
                dwFlags: MOUSEEVENTF_MOVE,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    #[expect(
        unsafe_code,
        reason = "one SendInput call, the foreign input under test"
    )]
    // SAFETY: one fully initialized INPUT and its size.
    let sent = unsafe { SendInput(&[input], i32::try_from(size_of::<INPUT>()).expect("small")) };
    assert_eq!(sent, 1, "the foreign move went out");
}
