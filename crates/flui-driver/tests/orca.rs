//! The scenario app's form spoken by the real Orca (`spoken`), on a desktop of the test's own
//! (`linux_desktop`).
//!
//! Orca runs with no speech server and writes each utterance to its debug log (`--debug-file`).
//! Keys reach the app through XTEST, so Orca hears them too, as it does on a person's desktop,
//! and echoes what is typed.

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::Duration;

use flui_driver::os_input::OsDevice;
use flui_driver::{Locator, expect};

use crate::linux_desktop::{Children, Desktop, available, give_keyboard};
use crate::scenarios::certify;
use crate::spoken::{Ear, ScreenReader, Words, fill_in_the_form};

/// What Orca loads as the person's own customizations: each line of its log reaches the file as
/// it is written, not once a buffer fills.
const CUSTOMIZATIONS: &str = "from orca import debug\n\
                              debug.debugFile.reconfigure(line_buffering=True)\n";

/// Orca on a [`Desktop`], ended with it.
struct Orca {
    log: PathBuf,
    process: Children,
}

impl Orca {
    /// Orca, once it says that it runs. `None` where it is not installed or the user already runs
    /// one, which fails where `FLUI_REQUIRE_ORCA` is set.
    fn start(desktop: &Desktop) -> Option<Self> {
        use std::os::unix::process::CommandExt as _;
        let lacks = if !available("orca") {
            Some("Orca is not installed")
        } else if already_running() {
            Some("the user already runs an Orca")
        } else {
            None
        };
        if let Some(lacks) = lacks {
            assert!(
                std::env::var_os("FLUI_REQUIRE_ORCA").is_none(),
                "FLUI_REQUIRE_ORCA is set, and {lacks}"
            );
            eprintln!("skipped: {lacks}");
            return None;
        }
        let home = desktop.runtime.path().join("orca-home");
        let data = home.join("orca");
        std::fs::create_dir_all(&data).expect("Orca's data directory");
        std::fs::write(data.join("orca-customizations.py"), CUSTOMIZATIONS)
            .expect("Orca's customizations");
        let log = desktop.runtime.path().join("orca.log");
        let process = Command::new("orca")
            .arg("--debug-file")
            .arg(&log)
            .env("DISPLAY", &desktop.display)
            // Set, though empty, it has Orca listen for keys the way it does under Wayland.
            .env_remove("WAYLAND_DISPLAY")
            .env("DBUS_SESSION_BUS_ADDRESS", &desktop.bus)
            .env("XDG_RUNTIME_DIR", desktop.runtime.path())
            .env("XDG_DATA_HOME", &home)
            .env("XDG_CONFIG_HOME", &home)
            .env("XDG_CACHE_HOME", &home)
            .env("GSETTINGS_BACKEND", "memory")
            // No speech server: none runs in this session, and none is started.
            .env("SPEECHD_CMD", "/nonexistent")
            .env("LC_ALL", "C.UTF-8")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0)
            .spawn()
            .expect("Orca starts");
        Some(Self {
            log,
            process: Children(vec![process]),
        })
    }
}

impl ScreenReader for Orca {
    const WORDS: Words = Words {
        hides: "password",
        typed: "•",
        erased: "•",
    };

    const HEARS_THE_LAST_CHARACTER_GO: bool = true;

    fn log(&self) -> PathBuf {
        self.log.clone()
    }

    /// An utterance is a line `… SPEECH OUTPUT: '<text>'`, then the voice's settings as Python
    /// writes them.
    fn utterances(lines: &str) -> Vec<String> {
        lines
            .lines()
            .filter_map(|line| line.split_once("SPEECH OUTPUT: '"))
            .map(|(_, said)| {
                ["' {", "' [{"]
                    .into_iter()
                    .find_map(|settings| said.rsplit_once(settings))
                    .map_or_else(|| said.trim_end_matches('\''), |(text, _)| text)
                    .to_owned()
            })
            .collect()
    }

    fn ended(&mut self) -> Option<String> {
        self.process.0[0]
            .try_wait()
            .expect("Orca's process")
            .map(|status| status.to_string())
    }
}

/// Whether the user runs an Orca of their own. Orca looks for one the same way and refuses to
/// start beside it, whatever buses it was given.
fn already_running() -> bool {
    use std::os::unix::fs::MetadataExt as _;
    let user = std::fs::metadata("/proc/self").expect("/proc").uid();
    Command::new("pgrep")
        .args(["--euid", &user.to_string(), "--exact", "orca"])
        .stdout(Stdio::null())
        .status()
        .is_ok_and(|found| found.success())
}

#[test]
fn a_form_is_filled_in_by_ear() {
    let Some(desktop) = Desktop::start() else {
        return;
    };
    let Some(orca) = Orca::start(&desktop) else {
        return;
    };
    let mut ear = Ear::new(orca);
    ear.hears("Orca starts", "screen reader on");
    let mut driver = desktop.session("form");
    expect(
        driver
            .main_window()
            .expect("a window")
            .locate(Locator::identifier("send")),
    )
    .timeout(Duration::from_secs(30))
    .to_have_count(1)
    .expect("the form shows");
    give_keyboard(&desktop.display);
    ear.hears("the window takes the keyboard", "flui-driver scenario name");
    certify(&mut driver, "orca", &[OsDevice::Keyboard]);
    fill_in_the_form(&mut driver, &mut ear);
}
