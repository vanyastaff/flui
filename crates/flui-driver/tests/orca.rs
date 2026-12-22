//! The scenario app's form spoken by the real Orca, on a desktop of the test's own
//! (`linux_desktop`).
//!
//! Nobody listens: Orca runs with no speech server and writes each utterance to its debug log
//! (`--debug-file`), which the test reads. Keys reach the app through XTEST, so Orca hears them
//! too, as it does on a person's desktop, and echoes what is typed.
//!
//! The words are the application's own and the few of Orca's that every version says ("blank",
//! "selected", "pressed"): how it names a role changes from one version to the next.

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use flui_driver::os_input::OsDevice;
use flui_driver::{Locator, expect};

use crate::linux_desktop::{
    Children, Desktop, PATIENCE, available, certify, give_keyboard, press_keys,
};

/// What Orca loads as the person's own customizations: each line of its log reaches the file as
/// it is written, not once a buffer fills.
const CUSTOMIZATIONS: &str = "from orca import debug\n\
                              debug.debugFile.reconfigure(line_buffering=True)\n";

/// How long Orca writes nothing once it has nothing left to do.
const QUIET: Duration = Duration::from_millis(300);

/// Orca on a [`Desktop`], ended with it.
struct Orca {
    log: PathBuf,
    /// How much of the log the test has read.
    read: usize,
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
        let mut orca = Self {
            log,
            read: 0,
            process: Children(vec![process]),
        };
        orca.hears("Orca starts", "screen reader on");
        Some(orca)
    }

    /// The words Orca said past byte `from` of its log, and where the last whole line ends.
    fn said_since(&self, from: usize) -> (String, usize) {
        let log = std::fs::read(&self.log).unwrap_or_default();
        let end = log
            .iter()
            .rposition(|byte| *byte == b'\n')
            .map_or(from, |last| last + 1);
        let fresh = String::from_utf8_lossy(log.get(from..end).unwrap_or_default());
        let said = fresh
            .lines()
            .filter_map(spoken)
            .flat_map(words)
            .collect::<Vec<String>>()
            .join(" ");
        (said, end)
    }

    /// Waits until Orca has nothing left to do, which its log shows by standing still, as a
    /// person hears it out before the next key. A key that finds it still taking in the
    /// window's activation moves its focus without a word.
    fn settles(&self) {
        let written = || std::fs::metadata(&self.log).map_or(0, |log| log.len());
        let deadline = Instant::now() + PATIENCE;
        let mut before = written();
        loop {
            std::thread::sleep(QUIET);
            let now = written();
            if now == before {
                return;
            }
            assert!(Instant::now() < deadline, "Orca is still at work");
            before = now;
        }
    }

    /// Waits until Orca has said the words of `expected` in their order, others among them,
    /// after what the last call heard.
    fn hears(&mut self, step: &str, expected: &str) {
        let expected = words(expected).collect::<Vec<String>>();
        let deadline = Instant::now() + PATIENCE;
        loop {
            let (said, _) = self.said_since(self.read);
            let mut heard = said.split(' ');
            if expected
                .iter()
                .all(|word| heard.any(|candidate| candidate == word))
            {
                self.settles();
                let (said, end) = self.said_since(self.read);
                eprintln!("{step}: {said:?}");
                self.read = end;
                return;
            }
            // Orca runs once per user, and refuses to start beside another.
            let running = self.process.0[0].try_wait().expect("Orca's process");
            assert!(running.is_none(), "{step}: Orca ended, {running:?}");
            assert!(
                Instant::now() < deadline,
                "{step}: Orca is to say {expected:?}, and said {said:?}"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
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

/// The utterance a line of Orca's log records: `… SPEECH OUTPUT: '<text>'`, then the voice's
/// settings as Python writes them.
fn spoken(line: &str) -> Option<&str> {
    let (_, said) = line.split_once("SPEECH OUTPUT: '")?;
    let text = ["' {", "' [{"]
        .into_iter()
        .find_map(|settings| said.rsplit_once(settings))
        .map_or_else(|| said.trim_end_matches('\''), |(text, _)| text);
    Some(text)
}

/// The words of `text`, in lower case and without the punctuation around them: both are Orca's
/// own.
fn words(text: &str) -> impl Iterator<Item = String> {
    text.split_whitespace()
        .map(|word| {
            word.trim_matches(|c: char| c.is_ascii_punctuation())
                .to_lowercase()
        })
        .filter(|word| !word.is_empty())
}

/// A person who hears the form and never sees it fills it in and sends it: what each step says
/// names where they are, reads back what they typed and moved over, and keeps the PIN to itself.
#[test]
fn a_form_is_filled_in_by_ear() {
    let Some(desktop) = Desktop::start() else {
        return;
    };
    let Some(mut orca) = Orca::start(&desktop) else {
        return;
    };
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
    orca.hears("the window takes the keyboard", "flui-driver scenario name");
    certify(&mut driver, "orca", &[OsDevice::Keyboard]);
    let mut step = |keys: &[&str], expected: &str| {
        press_keys(&mut driver, keys);
        orca.hears(&keys.join(" "), expected);
        orca.read
    };

    // A field of one line.
    step(&["A", "d", "a"], "a d a");
    step(&["ArrowLeft"], "a");
    step(&["Shift+Home"], "ad selected");
    step(&["ArrowRight"], "unselected");
    step(&["Backspace"], "d");

    // A field that hides what it holds.
    let pin = step(&["Tab"], "pin password");
    step(&["7"], "•");
    step(&["3"], "•");
    let past_pin = step(&["Backspace"], "•");

    // A field of many lines, read a line at a time.
    step(&["Tab"], "message");
    step(&["o", "n", "e", "Enter", "t", "w", "o"], "o n e t w o");
    step(&["Enter", "Enter", "t", "e", "n"], "t e n");
    step(&["ArrowUp"], "blank");
    step(&["ArrowUp"], "two");
    step(&["Shift+ArrowUp"], "selected");
    step(&["Control+Home"], "one");
    step(&["Control+a"], "selected");

    // The controls, by name and state, and the line that says the form is sent.
    step(&["Tab"], "updates not pressed");
    step(&[" "], "pressed");
    step(&["Tab"], "volume 30");
    step(&["ArrowRight"], "40");
    step(&["Tab"], "send");
    step(&[" "], "message sent");
    step(&["Shift+Tab"], "volume 40");

    let (said, _) = orca.said_since(pin);
    let (after, _) = orca.said_since(past_pin);
    let secret = said
        .strip_suffix(after.as_str())
        .expect("the same log, read on");
    assert!(
        !secret.contains(['7', '3']),
        "Orca spoke the PIN's digits: {secret:?}"
    );
}
