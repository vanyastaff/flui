//! What a phone's operating system does to an application, on a live Android emulator and a live
//! iOS Simulator: a touch, a key, a trip to the home screen, a rotation, a change of appearance,
//! a link, a copy another process reads.
//!
//! The host events application (`tests/fixtures/host_events_app/`) shows each of them as a line of
//! text. `flui run --agent` launches it as the counter scenario does ([`super::cli_live_agent`]),
//! `adb` or `simctl` does the system's part, and the line is read back through the agent. Its
//! journals start empty in a new process or a second `android_main`, so the presses made before a
//! step are looked for after it.
//!
//! Each scenario runs where `FLUI_CLI_LIVE_DEVICE` names a device of its kind that is not a
//! phone somebody uses: it leaves the device rotated, dark and in another application.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc;
use std::time::Duration;

use serde_json::{Value, json};
use tempfile::TempDir;

use crate::cli_agent::Mcp;

use super::cli_live_agent::{
    Edits, Session, button, connect, counter_project, launch, nodes, repo_root,
};

/// How long the application stays away on each trip: past the time either system takes to stop
/// drawing it, short of the time it would be suspended for good.
const AWAY: Duration = Duration::from_secs(5);

/// The host events application as a project of its own: the counter's, with the fixture as its
/// module and `hostevents` as the scheme its links have.
fn host_events_project(workdir: &Path, name: &str) -> PathBuf {
    let project = counter_project(workdir, name);
    let manifest_path = project.join("Cargo.toml");
    let manifest = std::fs::read_to_string(&manifest_path).expect("read the project manifest");
    std::fs::write(
        &manifest_path,
        format!(
            "{manifest}\n[package.metadata.flui.declares]\nschema = 3\n\
             url-schemes = [\"hostevents\"]\n"
        ),
    )
    .expect("write the project manifest");
    std::fs::copy(
        repo_root().join("tests/fixtures/host_events_app/app.rs"),
        project.join("src/app.rs"),
    )
    .expect("copy the host events application");
    std::fs::write(
        project.join("src/lib.rs"),
        "//! The host events application, started on every platform.\n\n\
         pub mod app;\n\n\
         /// Start the application.\n\
         #[flui::main]\n\
         pub fn run() -> Result<(), flui::LaunchError> {\n    \
         app::run()\n}\n",
    )
    .expect("write the library root");
    project
}

/// The application running on `device`, and the agent's client that reads it.
struct Running {
    mcp: Mcp,
    _run: Session,
    events: mpsc::Receiver<Value>,
    _workdir: TempDir,
}

impl Running {
    fn start(name: &str, device: &str) -> Self {
        let workdir = TempDir::new().expect("scaffold workdir");
        let project = host_events_project(workdir.path(), name);
        let (events, run, started) = launch(&project, device, Edits::Ignored, &[]);
        started.unwrap_or_else(|message| panic!("{message}"));
        let mcp = connect(&project, None, &events);
        Self {
            mcp,
            _run: run,
            events,
            _workdir: workdir,
        }
    }

    /// Waits until the line `name` has a value `wanted` accepts, and returns it.
    fn line(&mut self, name: &str, wanted: impl Fn(&str) -> bool) -> String {
        self.mcp
            .read_until(&self.events, &format!("`{name}` line as wanted"), |tree| {
                line(tree, name)
                    .filter(|value| wanted(value))
                    .map(str::to_owned)
            })
    }

    /// Presses the button named `name` through the agent.
    fn press(&mut self, name: &str) {
        let element = self
            .mcp
            .read_until(&self.events, &format!("{name} button"), |tree| {
                button(tree, name)
            });
        self.mcp
            .call(
                "element_perform_action",
                json!({ "target": { "element": element }, "action": "invoke" }),
            )
            .unwrap_or_else(|error| panic!("pressing {name} failed: {error}"));
    }

    /// The middle of the node named `name`, in the surface's pixels.
    fn middle_of(&mut self, name: &str) -> (i64, i64) {
        self.mcp
            .read_until(&self.events, &format!("{name:?} with its place"), |tree| {
                let node = nodes(tree).into_iter().find(|node| node["name"] == name)?;
                let side = |key: &str| node["surface_rect"][key].as_f64();
                let (x, y) = (side("x")?, side("y")?);
                let (width, height) = (side("width")?, side("height")?);
                #[expect(
                    clippy::cast_possible_truncation,
                    reason = "a place on a phone's screen, in whole pixels"
                )]
                let middle = (
                    (x + width / 2.0).round() as i64,
                    (y + height / 2.0).round() as i64,
                );
                Some(middle)
            })
    }
}

/// The value of the application's line `name: value`.
fn line<'a>(tree: &'a Value, name: &str) -> Option<&'a str> {
    nodes(tree).into_iter().find_map(|node| {
        let text = node["name"].as_str().or(node["value"].as_str())?;
        text.strip_prefix(name)?.strip_prefix(": ").or_else(|| {
            // A journal with no entry yet: the trailing space is not kept in a name.
            (text.trim_end() == format!("{name}:")).then_some("")
        })
    })
}

/// Whether `journal` holds `entries` one after another.
fn went_through(journal: &str, entries: &[&str]) -> bool {
    journal.contains(&entries.join(", "))
}

/// Runs a tool of the device's system and returns its output.
fn tool(program: &str, arguments: &[&str]) -> String {
    let output = Command::new(program)
        .args(arguments)
        .output()
        .unwrap_or_else(|error| panic!("start {program}: {error}"));
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(
        output.status.success(),
        "{program} {arguments:?} failed: {text}{}",
        String::from_utf8_lossy(&output.stderr)
    );
    eprintln!("{program} {arguments:?}: {}", text.trim());
    text
}

/// The device the environment names, where `kind` accepts it; says why the test skips otherwise.
fn live_device(test: &str, kind: &str, accepts: impl Fn(&str) -> bool) -> Option<String> {
    let device = std::env::var("FLUI_CLI_LIVE_DEVICE")
        .ok()
        .filter(|device| accepts(device));
    if device.is_none() {
        eprintln!("skipping {test}: set FLUI_CLI_LIVE_DEVICE to {kind} to run it there");
    }
    device
}

/// Android delivers a touch, a mouse press, a key and Back to the application; tells it of a trip
/// to the home screen, a low memory level and a link; and changes the rotation and the night mode
/// under it without starting it over.
#[test]
fn an_android_emulator_reaches_the_application() {
    const NAME: &str = "flui_host_events";
    let Some(serial) = live_device(
        "an_android_emulator_reaches_the_application",
        "a running emulator (`emulator-5554`)",
        |device| device.starts_with("emulator-"),
    ) else {
        return;
    };
    let package = format!("com.test.{NAME}");
    let component = format!("{package}/dev.flui.platform.FluiActivity");
    let shell = |arguments: &[&str]| {
        let mut all = vec!["-s", serial.as_str(), "shell"];
        all.extend(arguments);
        let answer = tool("adb", &all);
        // `am` ends with success and this line where it started nothing.
        assert!(!answer.contains("Error: "), "adb {arguments:?}: {answer}");
        answer
    };
    let mut app = Running::start(NAME, &serial);
    app.line("states", |states| states.ends_with("Resumed"));

    // Input the system injects goes the way a finger's, a mouse's and a keyboard's does.
    let (x, y) = app.middle_of("Press here");
    let (x, y) = (x.to_string(), y.to_string());
    shell(&["input", "tap", &x, &y]);
    app.line("presses", |presses| presses == "Touch");
    shell(&["input", "mouse", "tap", &x, &y]);
    app.line("presses", |presses| presses == "Touch, Mouse");
    shell(&["input", "keyevent", "KEYCODE_K"]);
    app.line("key", |key| key == "k");

    app.press("Copy");
    app.line("clipboard", |clipboard| clipboard == "written");
    app.press("Paste");
    app.line("clipboard", |clipboard| {
        clipboard == "pasted from the host events application"
    });

    // Home stops the Activity, and the launcher's intent, which names its component, starts it
    // again in the same process.
    shell(&["input", "keyevent", "KEYCODE_HOME"]);
    std::thread::sleep(AWAY);
    let launcher = [
        "am",
        "start",
        "-W",
        "-a",
        "android.intent.action.MAIN",
        "-c",
        "android.intent.category.LAUNCHER",
        "-n",
        &component,
    ];
    shell(&launcher);
    app.line("states", |states| {
        went_through(states, &["Inactive", "Hidden", "Paused", "Hidden"])
            && states.ends_with("Resumed")
    });
    app.line("notices", |notices| notices.contains("SessionEnded"));

    shell(&["am", "send-trim-memory", &package, "RUNNING_CRITICAL"]);
    app.line("notices", |notices| {
        notices.contains("MemoryPressure(Critical)")
    });

    // Each of these recreates an Activity that does not declare the change.
    app.line("surface", is_portrait);
    shell(&["settings", "put", "system", "accelerometer_rotation", "0"]);
    shell(&["settings", "put", "system", "user_rotation", "1"]);
    app.line("surface", |surface| !is_portrait(surface));
    shell(&["settings", "put", "system", "user_rotation", "0"]);
    app.line("surface", is_portrait);
    app.line("brightness", |brightness| brightness == "Light");
    shell(&["cmd", "uimode", "night", "yes"]);
    app.line("brightness", |brightness| brightness == "Dark");
    app.line("presses", |presses| presses == "Touch, Mouse");

    // A link opens its route in the running application, and Back leaves it.
    shell(&[
        "am",
        "start",
        "-W",
        "-a",
        "android.intent.action.VIEW",
        "-d",
        "hostevents:///item/7",
        "-p",
        &package,
    ]);
    app.line("item", |item| item == "7");
    shell(&["input", "keyevent", "KEYCODE_BACK"]);
    app.line("presses", |presses| presses == "Touch, Mouse");
}

/// iOS tells the application of a trip to another application and a change of appearance without
/// starting it over, opens a link in it, and hands what it copied to another process.
#[test]
fn an_ios_simulator_reaches_the_application() {
    const NAME: &str = "flui_host_events";
    // A Simulator is named by its UDID, a phone by a shorter identifier.
    let Some(udid) = live_device(
        "an_ios_simulator_reaches_the_application",
        "the UDID of a booted Simulator",
        |device| device.len() == 36 && device.matches('-').count() == 4,
    ) else {
        return;
    };
    // A bundle identifier has no underscore: `flui build` writes a hyphen for it.
    let bundle = format!("com.test.{}", NAME.replace('_', "-"));
    let simctl = |command: &str, arguments: &[&str]| {
        let mut all = vec!["simctl", command, udid.as_str()];
        all.extend(arguments);
        tool("xcrun", &all)
    };
    let mut app = Running::start(NAME, &udid);
    app.line("states", |states| states.ends_with("Resumed"));

    app.press("Copy");
    app.line("clipboard", |clipboard| clipboard == "written");
    assert_eq!(
        simctl("pbpaste", &[]).trim(),
        "from the host events application",
        "another process reads what the application copied"
    );

    simctl("launch", &["com.apple.Preferences"]);
    std::thread::sleep(AWAY);
    simctl("launch", &[&bundle]);
    app.line("states", |states| {
        went_through(states, &["Inactive", "Hidden", "Paused", "Hidden"])
            && states.ends_with("Resumed")
    });
    app.line("notices", |notices| notices.contains("SessionEnded"));

    app.line("brightness", |brightness| brightness == "Light");
    simctl("ui", &["appearance", "dark"]);
    app.line("brightness", |brightness| brightness == "Dark");
    app.line("clipboard", |clipboard| clipboard == "written");

    // The system asks a person once whether another application's link may open this one, and
    // keeps the answer here.
    simctl(
        "spawn",
        &[
            "defaults",
            "write",
            "com.apple.launchservices.schemeapproval",
            "com.apple.CoreSimulator.CoreSimulatorBridge-->hostevents",
            &bundle,
        ],
    );
    simctl("openurl", &["hostevents:///item/7"]);
    app.line("item", |item| item == "7");
}

/// Whether a surface of `width`x`height` stands upright.
fn is_portrait(surface: &str) -> bool {
    let (width, height) = surface
        .split_once('x')
        .expect("BUG: the application writes its surface as `width`x`height`");
    let side = |text: &str| text.parse::<f64>().expect("BUG: a side is a number");
    side(width) < side(height)
}
