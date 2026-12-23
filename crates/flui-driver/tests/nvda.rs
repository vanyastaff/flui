//! The scenario app's form spoken by the real NVDA (`spoken`), on the desktop that takes the
//! user's input.
//!
//! `FLUI_NVDA` names the `nvda.exe` of a portable copy, which the test starts with settings of
//! its own and a voice that makes no sound; without it the test is skipped, unless
//! `FLUI_REQUIRE_NVDA` is set. NVDA runs once per
//! desktop, and a second one ends the first, so a test that finds the person's own running
//! starts nothing and fails.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use flui_driver::lane::windows::job::KillOnCloseJob;
use flui_driver::os_input::OsDevice;

use crate::nvda_log;
use crate::private_desktop::{self, LiveDesktop};
use crate::scenarios::certify;
use crate::spoken::{Ear, ScreenReader, Words, fill_in_the_form};
use crate::windows_desktop::{give_keyboard, input_desktop_for, live_job, session};

/// Settings that keep NVDA to itself: no voice, no braille display looked for, no question to
/// the person, nothing asked of the network. The version is that of NVDA 2026.3's settings, so
/// none are brought up to date.
const SETTINGS: &str = "schemaVersion = 25
[general]
showWelcomeDialogAtStartup = False
saveConfigurationOnExit = False
playStartAndExitSounds = False
[update]
autoCheck = False
askedAllowUsageStats = True
[speech]
synth = silence
[braille]
display = noBraille
";

/// How long NVDA takes to start on a cold runner, and to end.
const START: Duration = Duration::from_secs(120);
const END: Duration = Duration::from_secs(20);

/// NVDA on this desktop, ended with the test.
struct Nvda {
    program: PathBuf,
    process: Child,
    home: tempfile::TempDir,
    /// Ends it where the test ends without a word.
    _job: KillOnCloseJob,
}

impl Nvda {
    /// NVDA, once it runs. `None` where `FLUI_NVDA` names none, which fails where
    /// `FLUI_REQUIRE_NVDA` is set.
    fn start(live: &LiveDesktop) -> Option<Self> {
        let Some(program) = std::env::var_os("FLUI_NVDA").map(PathBuf::from) else {
            assert!(
                std::env::var_os("FLUI_REQUIRE_NVDA").is_none(),
                "FLUI_REQUIRE_NVDA is set, and FLUI_NVDA names no nvda.exe"
            );
            eprintln!("skipped: FLUI_NVDA names no nvda.exe");
            return None;
        };
        // It answers with 0 where one runs.
        let running = told(&program, "--check-running").expect("FLUI_NVDA names an nvda.exe");
        assert!(!running, "an NVDA already runs on this desktop");
        let home = tempfile::tempdir().expect("a temporary directory");
        std::fs::write(home.path().join("nvda.ini"), SETTINGS).expect("NVDA's settings");
        let job = live_job(live);
        let process = job
            .spawn_suspended(
                Command::new(&program)
                    // No start message and no window of its own.
                    .arg("--minimal")
                    .arg("--disable-addons")
                    .arg("--lang=en")
                    // Input and output: each key it takes and each thing it says.
                    .arg("--log-level=12")
                    .arg(argument("--log-file=", &home.path().join("nvda.log")))
                    .arg(argument("--config-path=", home.path()))
                    .stdout(Stdio::null())
                    .stderr(Stdio::null()),
            )
            .and_then(flui_driver::lane::windows::job::SuspendedChild::resume)
            .expect("NVDA starts");
        let mut nvda = Self {
            program,
            process,
            home,
            _job: job,
        };
        let deadline = Instant::now() + START;
        while !std::fs::read_to_string(nvda.log())
            .is_ok_and(|log| log.lines().any(|line| line == "NVDA initialized"))
        {
            let ended = nvda.ended();
            assert!(
                ended.is_none() && Instant::now() < deadline,
                "NVDA does not start ({ended:?}); its log:\n{}",
                std::fs::read_to_string(nvda.log()).unwrap_or_default()
            );
            std::thread::sleep(Duration::from_millis(100));
        }
        Some(nvda)
    }
}

/// `name` and `path` as one argument.
fn argument(name: &str, path: &Path) -> std::ffi::OsString {
    let mut argument = std::ffi::OsString::from(name);
    argument.push(path);
    argument
}

/// Whether the copy of NVDA at `program`, asked `question`, answers with success.
fn told(program: &Path, question: &str) -> std::io::Result<bool> {
    Command::new(program)
        .arg(question)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|status| status.success())
}

impl ScreenReader for Nvda {
    const WORDS: Words = Words {
        hides: "protected",
        typed: "star",
        erased: "bullet",
    };

    const HEARS_THE_LAST_CHARACTER_GO: bool = false;

    fn log(&self) -> PathBuf {
        self.home.path().join("nvda.log")
    }

    fn utterances(lines: &str) -> Vec<String> {
        nvda_log::utterances(lines)
    }

    fn ended(&mut self) -> Option<String> {
        self.process
            .try_wait()
            .expect("NVDA's process")
            .map(|status| status.to_string())
    }
}

impl Drop for Nvda {
    /// Asked to end, NVDA takes back the word that a screen reader runs, which Windows keeps
    /// past a process killed.
    fn drop(&mut self) {
        let _ = told(&self.program, "--quit");
        let deadline = Instant::now() + END;
        while matches!(self.process.try_wait(), Ok(None)) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

#[test]
fn a_form_is_filled_in_by_ear() {
    let live = private_desktop::require();
    if !input_desktop_for("nvda::a_form_is_filled_in_by_ear") {
        return;
    }
    let Some(nvda) = Nvda::start(&live) else {
        return;
    };
    let log = nvda.log();
    let mut ear = Ear::new(nvda);
    let dir = tempfile::tempdir().expect("a temporary directory");
    let mut driver = session(&live, "form", &dir);
    give_keyboard(&live, &mut driver, "send");
    ear.hears("the window takes the keyboard", "flui-driver scenario name");
    certify(&mut driver, "nvda", &[OsDevice::Keyboard]);
    fill_in_the_form(&mut driver, &mut ear);
    let failed = nvda_log::failed_scripts(&std::fs::read_to_string(log).expect("NVDA's log"));
    assert!(
        failed.is_empty(),
        "NVDA was cut short on a key by an error the app answered with:\n{}",
        failed.join("\n")
    );
}
