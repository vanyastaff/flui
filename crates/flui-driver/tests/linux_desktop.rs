//! A Linux desktop of a test's own: an X virtual framebuffer on a display no other server holds,
//! a session bus and the AT-SPI bus beside it, with AT-SPI turned on there as a screen reader
//! does. The scenario app (`examples/scenario_app.rs`) and the lane are pointed at them, and the
//! person's desktop is never touched. A host without Xvfb, `dbus-daemon` or
//! `at-spi-bus-launcher` skips the tests that need one, and fails them where
//! `FLUI_REQUIRE_ATSPI` is set, as CI's `test` job does.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use flui_driver::lane::x11::X11Lane;
use flui_driver::os_input::OsDevice;
use flui_driver::{Driver, InputPath, InputPolicy, Isolation, Launch, Scenario, WindowSpec};

use crate::scenarios;

/// Where distributions put `at-spi-bus-launcher`.
const LAUNCHERS: &[&str] = &[
    "/usr/libexec/at-spi-bus-launcher",
    "/usr/lib/at-spi2-core/at-spi-bus-launcher",
    "/usr/lib/at-spi-bus-launcher",
];

/// How long the buses take to come up, and a launched app to show its window with content.
pub const PATIENCE: Duration = Duration::from_secs(60);

/// The programs a desktop started, each leading a process group of its own, killed with what
/// they started when dropped, also when the desktop fails to start.
pub struct Children(pub Vec<Child>);

impl Drop for Children {
    fn drop(&mut self) {
        for child in self.0.iter_mut().rev() {
            let _ = Command::new("kill")
                .args(["-KILL", "--", &format!("-{}", child.id())])
                .status();
            let _ = child.wait();
        }
    }
}

/// An X server, a session bus and the AT-SPI bus of the test's own.
pub struct Desktop {
    pub display: String,
    pub bus: String,
    _children: Children,
    pub runtime: tempfile::TempDir,
}

pub fn available(program: &str) -> bool {
    Command::new(program)
        .arg("--help")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok()
}

fn dbus_send(bus: &str, args: &[&str]) -> Option<String> {
    let output = Command::new("dbus-send")
        .env("DBUS_SESSION_BUS_ADDRESS", bus)
        .args(["--session", "--print-reply"])
        .args(args)
        .stderr(Stdio::null())
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

impl Desktop {
    /// The desktop, or `None` where a program is missing, which fails where `FLUI_REQUIRE_ATSPI`
    /// is set.
    pub fn start() -> Option<Self> {
        let launcher = LAUNCHERS.iter().map(Path::new).find(|path| path.exists());
        let (Some(launcher), true, true, true) = (
            launcher,
            available("Xvfb"),
            available("dbus-daemon"),
            available("dbus-send"),
        ) else {
            assert!(
                std::env::var_os("FLUI_REQUIRE_ATSPI").is_none(),
                "FLUI_REQUIRE_ATSPI is set and Xvfb, dbus-daemon, dbus-send or \
                 at-spi-bus-launcher is missing"
            );
            eprintln!("skipped: no Xvfb, dbus-daemon, dbus-send or at-spi-bus-launcher");
            return None;
        };
        use std::os::unix::process::CommandExt as _;
        let runtime = tempfile::Builder::new()
            .prefix("flui-driver-x11-")
            .permissions(
                <std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700),
            )
            .tempdir()
            .expect("a runtime directory");
        let mut children = Children(Vec::new());
        let (server, display) = flui_native::testing::xvfb::start(|command| {
            command
                .args(["-screen", "0", "1280x1024x24"])
                .process_group(0);
        })
        .expect("Xvfb starts");
        children.0.push(server);
        let bus = format!("unix:path={}", runtime.path().join("bus").display());
        let mut session = Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--print-address=1"])
            .arg(format!("--address={bus}"))
            .env("DISPLAY", &display)
            .env("XDG_RUNTIME_DIR", runtime.path())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .process_group(0)
            .spawn()
            .expect("dbus-daemon starts");
        let stdout = session.stdout.take().expect("piped");
        children.0.push(session);
        // The address is printed once the bus listens.
        std::io::BufRead::read_line(&mut std::io::BufReader::new(stdout), &mut String::new())
            .expect("dbus-daemon prints its address");
        children.0.push(
            Command::new(launcher)
                .arg("--launch-immediately")
                .env("DBUS_SESSION_BUS_ADDRESS", &bus)
                .env("DISPLAY", &display)
                .env("XDG_RUNTIME_DIR", runtime.path())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .process_group(0)
                .spawn()
                .expect("at-spi-bus-launcher starts"),
        );
        // Asked only once the launcher holds its name: asking the name before would have the bus
        // start a second launcher.
        let deadline = Instant::now() + PATIENCE;
        loop {
            let owned = dbus_send(
                &bus,
                &[
                    "--dest=org.freedesktop.DBus",
                    "/org/freedesktop/DBus",
                    "org.freedesktop.DBus.NameHasOwner",
                    "string:org.a11y.Bus",
                ],
            );
            if owned.is_some_and(|reply| reply.contains("boolean true")) {
                break;
            }
            assert!(Instant::now() < deadline, "the AT-SPI bus did not come up");
            std::thread::sleep(Duration::from_millis(20));
        }
        dbus_send(
            &bus,
            &[
                "--dest=org.a11y.Bus",
                "/org/a11y/bus",
                "org.freedesktop.DBus.Properties.Set",
                "string:org.a11y.Status",
                "string:IsEnabled",
                "variant:boolean:true",
            ],
        )
        .expect("AT-SPI turns on");
        Some(Self {
            display,
            bus,
            _children: children,
            runtime,
        })
    }

    /// The scenario app `app`, built from this crate's example in its debug profile, on this
    /// desktop.
    pub fn app(&self, app: &str) -> Launch {
        Launch::cargo_example("scenario_app")
            .package("flui-driver")
            .env("FLUI_DRIVER_SCENARIO_APP", app)
            .env("DISPLAY", &self.display)
            .env("WAYLAND_DISPLAY", "")
            .env("DBUS_SESSION_BUS_ADDRESS", &self.bus)
            .env("XDG_RUNTIME_DIR", self.runtime.path())
            .connect_wait(PATIENCE)
    }

    pub fn lock(&self) -> PathBuf {
        self.runtime.path().join("os-input.lock")
    }

    /// The X11 lane for the app whose process is `pid`, on this desktop.
    pub fn lane(&self, pid: u32) -> X11Lane {
        X11Lane::try_new(pid, Some(self.display.clone()), Isolation::Xvfb)
            .expect("the lane runs on an X virtual framebuffer")
            .with_session_bus(self.bus.clone())
    }

    /// A session of the scenario app `app` with the X11 lane attached, once the app shows its
    /// window.
    pub fn session(&self, app: &str) -> Driver {
        self.session_with(app, Vec::new())
    }

    /// As [`Self::session`], with `env` in the app's environment.
    pub fn session_with(&self, app: &str, env: Vec<(&str, std::ffi::OsString)>) -> Driver {
        let launch = env
            .into_iter()
            .fold(self.app(app), |launch, (name, value)| {
                launch.env(name, value)
            });
        let mut driver = Driver::launch(launch).expect("the scenario app starts");
        let deadline = Instant::now() + PATIENCE;
        while driver.windows().expect("the app answers").is_empty() {
            assert!(
                Instant::now() < deadline,
                "the app showed no window with content within {PATIENCE:?}"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
        let pid = driver.app_pid().expect("a launched app has a process");
        driver
            .with_os_input_lock(self.lock())
            .with_lane(self.lane(pid))
            .expect("the lane starts")
    }

    /// Whether something on this desktop's session bus owns `name`.
    pub fn owns(&self, name: &str) -> bool {
        dbus_send(
            &self.bus,
            &[
                "--dest=org.freedesktop.DBus",
                "/org/freedesktop/DBus",
                "org.freedesktop.DBus.NameHasOwner",
                &format!("string:{name}"),
            ],
        )
        .is_some_and(|reply| reply.contains("boolean true"))
    }

    /// Sets `name` to `value` in the environment of every service the session bus starts from
    /// now on, as a person's session does at its start.
    pub fn activation_env(&self, name: &str, value: &str) {
        dbus_send(
            &self.bus,
            &[
                "--dest=org.freedesktop.DBus",
                "/org/freedesktop/DBus",
                "org.freedesktop.DBus.UpdateActivationEnvironment",
                &format!("dict:string:string:{name},{value}"),
            ],
        )
        .expect("the session bus takes the environment");
    }

    /// One motion through XTEST from a client other than the lane's: what another program faking
    /// input sends.
    pub fn foreign_motion(&self) {
        foreign_motion_on(&self.display);
    }
}

/// One motion through XTEST on `display` from a client other than the lane's.
pub fn foreign_motion_on(display: &str) {
    pointer_to(display, 7, 7);
}

/// Moves the pointer of `display` to `(x, y)` on its screen through XTEST, from a client other
/// than the lane's.
pub fn pointer_to(display: &str, x: i16, y: i16) {
    use x11rb::connection::Connection as _;
    use x11rb::protocol::xproto::ConnectionExt as _;
    use x11rb::protocol::xtest::ConnectionExt as _;
    let (connection, screen) = x11rb::rust_connection::RustConnection::connect(Some(display))
        .expect("the X server answers");
    let root = connection.setup().roots[screen].root;
    connection
        .xtest_fake_input(
            x11rb::protocol::xproto::MOTION_NOTIFY_EVENT,
            0,
            x11rb::CURRENT_TIME,
            root,
            x,
            y,
            0,
        )
        .expect("request");
    connection
        .get_input_focus()
        .expect("request")
        .reply()
        .expect("a round trip");
}

/// The one top-level window shown on `server`'s screen, which no window manager reparents: the
/// app's.
pub fn app_window(server: &impl x11rb::connection::Connection, screen: usize) -> u32 {
    use x11rb::protocol::xproto::{ConnectionExt as _, MapState};
    let shown: Vec<u32> = server
        .query_tree(server.setup().roots[screen].root)
        .expect("request")
        .reply()
        .expect("the tree")
        .children
        .into_iter()
        .filter(|&child| {
            server
                .get_window_attributes(child)
                .expect("request")
                .reply()
                .is_ok_and(|attributes| attributes.map_state == MapState::VIEWABLE)
        })
        .collect();
    let [app] = shown[..] else {
        panic!("one window shown on the server: {shown:?}");
    };
    app
}

/// Gives the app's window on `display` the keyboard, as the window manager of a person's desktop
/// does; keys reach the window under the pointer without it, and the app stays inactive.
pub fn give_keyboard(display: &str) {
    use x11rb::protocol::xproto::{ConnectionExt as _, InputFocus};
    let (server, screen) = x11rb::rust_connection::RustConnection::connect(Some(display))
        .expect("the X server answers");
    let app = app_window(&server, screen);
    server
        .set_input_focus(InputFocus::PARENT, app, x11rb::CURRENT_TIME)
        .expect("request");
    server
        .get_input_focus()
        .expect("request")
        .reply()
        .expect("a round trip");
}

/// Presses `chords` through the X server, for whatever holds the focus.
pub fn press_keys(driver: &mut Driver, chords: &[&str]) {
    let window = driver.main_window().expect("the app's window").id();
    driver
        .call_value(
            "element.press_keys",
            serde_json::json!({ "window": window, "keys": chords }),
        )
        .expect("the keys reach the app");
}

/// A certification run of `scenario` named `name`, taking `devices`, on `driver`.
pub fn certify(driver: &mut Driver, name: &str, devices: &[OsDevice]) {
    let scale = driver
        .main_window()
        .and_then(|mut window| window.placement())
        .expect("a placement")
        .scale;
    driver
        .declare(
            Scenario::new(name)
                .window(WindowSpec::new(
                    f64::from(scenarios::WINDOW.0),
                    f64::from(scenarios::WINDOW.1),
                    scale,
                ))
                .takes(devices.iter().copied(), Duration::from_secs(20))
                .certification(),
        )
        .expect("the window is the scenario's");
    assert_eq!(driver.input_policy(), InputPolicy::require(InputPath::Os));
}
