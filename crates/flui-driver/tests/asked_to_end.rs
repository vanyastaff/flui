//! A driver that is asked to end in the middle of a sequence of OS input lets go of what it holds,
//! and then ends as it was asked.
//!
//! The driver is the test in a process of its own ([`drive`]), with a lane that writes what is
//! pressed and let go to a file: what a process does as a signal ends it is not seen from inside.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use flui_driver::lane::{ActivityGuard, Lane, LaneCapabilities, PositionFidelity, send_guarded};
use flui_driver::protocol::session::Isolation;
use flui_driver::steps::OsEvent;
use flui_driver::{Error, Result};

/// The folder a driver of [`drive`] writes in, named to it by its parent.
const FOLDER: &str = "FLUI_TEST_ASKED_TO_END";

/// How often a [`NotingLane`] of this process let go of what it held.
static RELEASES: AtomicU32 = AtomicU32::new(0);

/// Writes each press, lift and release to `log`, and blocks in the text it is to type until the
/// file `go` is there. A quiet one writes nothing, and one that keeps its input refuses the first
/// release.
struct NotingLane {
    log: PathBuf,
    go: PathBuf,
    is_quiet: bool,
    keeps_its_input: bool,
}

impl NotingLane {
    fn note(&self, what: &str) {
        if self.is_quiet {
            return;
        }
        let before = std::fs::read_to_string(&self.log).unwrap_or_default();
        let after = self.log.with_extension("part");
        std::fs::write(&after, format!("{before}{what} ")).expect("the log is written");
        std::fs::rename(&after, &self.log).expect("the log is replaced whole");
    }
}

impl Lane for NotingLane {
    fn name(&self) -> &'static str {
        "noting"
    }

    fn capabilities(&self) -> LaneCapabilities {
        LaneCapabilities::new(Vec::new(), true, Isolation::Xvfb, PositionFidelity::Exact)
    }

    fn guard(&mut self) -> Option<&mut dyn ActivityGuard> {
        None
    }

    fn send(&mut self, event: &OsEvent) -> Result<()> {
        match event {
            OsEvent::KeyDown(_) => self.note("pressed"),
            OsEvent::KeyUp(_) => self.note("lifted"),
            OsEvent::Text(_) => wait_for(&self.go),
            other => panic!("no test sends {other:?}"),
        }
        Ok(())
    }

    fn release_all(&mut self) -> Result<()> {
        if std::mem::take(&mut self.keeps_its_input) {
            self.note("kept");
            return Err(Error::ReleaseFailed {
                lane: self.name().to_owned(),
                held: vec!["a".to_owned()],
                message: "the first release is refused".to_owned(),
                first: None,
            });
        }
        self.note("released");
        RELEASES.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

/// Waits until `file` is there.
fn wait_for(file: &Path) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !file.exists() {
        assert!(Instant::now() < deadline, "{} never came", file.display());
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// A key held for `hold`.
fn a_key_held(hold: OsEvent) -> [OsEvent; 3] {
    [
        OsEvent::KeyDown("a".into()),
        hold,
        OsEvent::KeyUp("a".into()),
    ]
}

/// A pause no test waits out.
fn a_long_pause() -> OsEvent {
    OsEvent::Pause(Duration::from_mins(10))
}

/// An event the lane is blocked in until it is told to go on ([`Driving::go_on`]).
#[cfg(unix)]
fn a_blocked_call() -> OsEvent {
    OsEvent::Text("a".into())
}

/// A driver in the middle of its sequence, its key down.
struct Driving {
    process: Child,
    folder: tempfile::TempDir,
}

impl Driving {
    /// How the process ended, and what it pressed, lifted and released.
    fn end(mut self) -> (ExitStatus, String) {
        let deadline = Instant::now() + Duration::from_secs(30);
        let status = loop {
            if let Some(status) = self.process.try_wait().expect("the driver is waited for") {
                break status;
            }
            if Instant::now() >= deadline {
                self.process.kill().expect("the driver runs");
                panic!("the driver did not end");
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        let log = std::fs::read_to_string(self.folder.path().join("log")).expect("it pressed");
        (status, log.trim_end().to_owned())
    }

    /// Lets the call the lane is blocked in end.
    #[cfg(unix)]
    fn go_on(&self) {
        std::fs::write(self.folder.path().join("go"), "").expect("the file is written");
    }
}

/// A driver whose test failed does not wait its pause out.
impl Drop for Driving {
    fn drop(&mut self) {
        // Both answer at once for one that ended.
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

/// The test `test`, the caller, started once more by `start` from the path of this binary: its
/// process runs `driver` and answers `None`, and the caller gets it once its key is down.
fn drive(
    test: &str,
    start: impl FnOnce(&Path) -> Command,
    driver: impl FnOnce(&mut NotingLane),
) -> Option<Driving> {
    if let Some(folder) = std::env::var_os(FOLDER).map(PathBuf::from) {
        driver(&mut NotingLane {
            log: folder.join("log"),
            go: folder.join("go"),
            is_quiet: false,
            keeps_its_input: false,
        });
        return None;
    }
    let folder = tempfile::tempdir().expect("a temporary directory");
    let process = start(&std::env::current_exe().expect("the test binary's path"))
        .args(["--exact", &format!("asked_to_end::{test}")])
        .env(FOLDER, folder.path())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("the driver starts");
    let driving = Driving { process, folder };
    wait_for(&driving.folder.path().join("log"));
    Some(driving)
}

#[cfg(unix)]
#[expect(
    unsafe_code,
    reason = "sets what a signal does to a process of the test's own"
)]
mod by_a_signal {
    use std::os::unix::process::ExitStatusExt as _;
    use std::sync::atomic::{AtomicBool, AtomicUsize};

    use libc::{SIGHUP, SIGINT, SIGTERM, c_int};

    use super::*;

    /// A driver whose signals do what they do by default, whatever started the test.
    fn drive_by_default(test: &str, events: [OsEvent; 3]) -> Option<Driving> {
        drive(
            &format!("by_a_signal::{test}"),
            |test| Command::new(test),
            |lane| {
                for signal in [SIGINT, SIGTERM, SIGHUP] {
                    // SAFETY: the default action of a signal that has one.
                    unsafe { libc::signal(signal, libc::SIG_DFL) };
                }
                let ran = send_guarded(lane, &events);
                panic!("the process outlived what asked it to end: {ran:?}");
            },
        )
    }

    fn ask(driving: &Driving, signals: &[c_int]) {
        let process = c_int::try_from(driving.process.id()).expect("a process id");
        for signal in signals {
            // SAFETY: a signal to a child of the test's that is not reaped.
            assert_eq!(unsafe { libc::kill(process, *signal) }, 0, "it was sent");
        }
    }

    /// The key is let go before the process ends by the signal it was sent, and the sequence goes no
    /// further, a pause in the middle of it included.
    #[test]
    fn it_lets_go_first() {
        for signal in [SIGINT, SIGTERM, SIGHUP] {
            let Some(driving) = drive_by_default("it_lets_go_first", a_key_held(a_long_pause()))
            else {
                return;
            };
            ask(&driving, &[signal]);
            let (status, log) = driving.end();
            assert_eq!(status.signal(), Some(signal), "{status}");
            assert_eq!(log, "pressed released", "signal {signal}");
        }
    }

    /// Asked again while its key is down, as a closed terminal and the shell in it both do, it lets
    /// go all the same.
    #[test]
    fn asked_again_it_still_lets_go() {
        for signals in [[SIGHUP, SIGHUP], [SIGTERM, SIGINT]] {
            let Some(driving) =
                drive_by_default("asked_again_it_still_lets_go", a_key_held(a_blocked_call()))
            else {
                return;
            };
            ask(&driving, &signals);
            driving.go_on();
            let (status, log) = driving.end();
            // Two signals sent together arrive in the order the system picks.
            let by = status.signal();
            assert!(by.is_some_and(|by| signals.contains(&by)), "{status}");
            // A signal that arrives as the call ends finds the lane at the key's own release.
            let logs = ["pressed released", "pressed lifted released"];
            assert!(logs.contains(&&*log), "{log}");
        }
    }

    /// A lane whose call never returns does not keep the process: it is held back for a while, for
    /// the release, and ends with the key down.
    #[test]
    fn a_call_that_hangs_does_not_keep_it() {
        let Some(driving) = drive_by_default(
            "a_call_that_hangs_does_not_keep_it",
            a_key_held(a_blocked_call()),
        ) else {
            return;
        };
        let asked = Instant::now();
        ask(&driving, &[SIGTERM]);
        let (status, log) = driving.end();
        let held_back = asked.elapsed();
        assert_eq!(status.signal(), Some(SIGTERM), "{status}");
        assert_eq!(log, "pressed");
        // It is 3 s, and a loaded machine takes its time.
        assert!((2..15).contains(&held_back.as_secs()), "{held_back:?}");
    }

    /// A release that fails is tried again before the process ends, which leaves no one to do so.
    #[test]
    fn a_release_that_fails_is_tried_again_first() {
        let Some(driving) = drive(
            "by_a_signal::a_release_that_fails_is_tried_again_first",
            |test| Command::new(test),
            |lane| {
                lane.keeps_its_input = true;
                // SAFETY: the default action of a signal that has one.
                unsafe { libc::signal(SIGTERM, libc::SIG_DFL) };
                let ran = send_guarded(lane, &a_key_held(a_long_pause()));
                panic!("the process outlived what asked it to end: {ran:?}");
            },
        ) else {
            return;
        };
        ask(&driving, &[SIGTERM]);
        let (status, log) = driving.end();
        assert_eq!(status.signal(), Some(SIGTERM), "{status}");
        assert_eq!(log, "pressed kept released");
    }

    /// A signal the process ignores stays ignored, as `nohup` has it.
    #[test]
    fn what_it_ignores_changes_nothing() {
        let Some(driving) = drive(
            "by_a_signal::what_it_ignores_changes_nothing",
            |test| {
                let mut ignoring = Command::new("/bin/sh");
                ignoring.args(["-c", "trap '' HUP; exec \"$0\" \"$@\""]);
                ignoring.arg(test);
                ignoring
            },
            |lane| send_guarded(lane, &a_key_held(a_blocked_call())).expect("it goes on"),
        ) else {
            return;
        };
        ask(&driving, &[SIGHUP]);
        driving.go_on();
        let (status, log) = driving.end();
        assert!(status.success(), "{status}");
        assert_eq!(log, "pressed lifted released");
    }

    /// Whether [`count`] was called with nothing released yet.
    static IS_EARLY: AtomicBool = AtomicBool::new(false);

    /// How often [`count`] was called.
    static ASKED: AtomicU32 = AtomicU32::new(0);

    extern "C" fn count(_signal: c_int) {
        IS_EARLY.fetch_or(RELEASES.load(Ordering::SeqCst) == 0, Ordering::SeqCst);
        ASKED.fetch_add(1, Ordering::SeqCst);
    }

    /// Makes [`count`] what `signal` does.
    fn count_each(signal: c_int) {
        let handler = count as extern "C" fn(c_int) as libc::sighandler_t;
        // SAFETY: `count` is async-signal-safe and takes the one argument it is given.
        unsafe { libc::signal(signal, handler) };
    }

    /// A handler of the process's own hears of the signal once, after the release, and the process
    /// goes on: the run says what ended it, and the next one is not ended by it.
    #[test]
    fn a_handler_of_its_own_is_asked_after_the_release() {
        let Some(driving) = drive(
            "by_a_signal::a_handler_of_its_own_is_asked_after_the_release",
            |test| Command::new(test),
            |lane| {
                count_each(SIGTERM);
                let ended = send_guarded(lane, &a_key_held(a_long_pause())).expect_err("asked");
                wait_for_asked(1);
                assert!(!IS_EARLY.load(Ordering::SeqCst), "it lets go first");
                lane.note(&format!("asked {}", ASKED.load(Ordering::SeqCst)));
                assert!(
                    matches!(&ended, Error::PartlySent { first, .. } if matches!(**first, Error::AskedToEnd { .. })),
                    "{ended:?}"
                );
                let short = OsEvent::Pause(Duration::from_millis(1));
                send_guarded(lane, &a_key_held(short)).expect("nothing asks any more");
            },
        ) else {
            return;
        };
        ask(&driving, &[SIGTERM]);
        let (status, log) = driving.end();
        assert!(status.success(), "{status}");
        assert_eq!(log, "pressed released asked 1 pressed lifted released");
    }

    /// A handler the process sets while a sequence is out is the one that stays.
    #[test]
    fn a_handler_set_meanwhile_stays() {
        let Some(driving) = drive(
            "by_a_signal::a_handler_set_meanwhile_stays",
            |test| Command::new(test),
            |lane| {
                let (log, go) = (lane.log.clone(), lane.go.clone());
                let setting = std::thread::spawn(move || {
                    wait_for(&log);
                    count_each(SIGTERM);
                    std::fs::write(&go, "").expect("the file is written");
                });
                send_guarded(lane, &a_key_held(a_blocked_call())).expect("nothing asked");
                setting.join().expect("the handler is set");
                // SAFETY: a signal to this process, which handles it.
                unsafe { libc::raise(SIGTERM) };
                lane.note(&format!("asked {}", ASKED.load(Ordering::SeqCst)));
            },
        ) else {
            return;
        };
        let (status, log) = driving.end();
        assert!(status.success(), "{status}");
        assert_eq!(log, "pressed lifted released asked 1");
    }

    /// Waits until [`count`] was called `asked` times: another thread may be the one a signal
    /// interrupts.
    fn wait_for_asked(asked: u32) {
        let deadline = Instant::now() + Duration::from_secs(30);
        while ASKED.load(Ordering::SeqCst) < asked {
            assert!(Instant::now() < deadline, "signal {asked} was never heard");
            std::thread::yield_now();
        }
    }

    /// A signal that comes after another of a kind the process handles is not lost with it, as what
    /// closes the terminal after a Ctrl-C.
    #[test]
    fn asked_in_two_ways_it_hears_both() {
        let Some(driving) = drive(
            "by_a_signal::asked_in_two_ways_it_hears_both",
            |test| Command::new(test),
            |lane| {
                let (log, go) = (lane.log.clone(), lane.go.clone());
                let signals = [SIGINT, SIGHUP];
                signals.into_iter().for_each(count_each);
                let asking = std::thread::spawn(move || {
                    wait_for(&log);
                    for signal in signals {
                        // SAFETY: a signal to this process, which handles it.
                        unsafe { libc::raise(signal) };
                    }
                    std::fs::write(&go, "").expect("the file is written");
                });
                send_guarded(lane, &a_key_held(a_blocked_call())).expect_err("asked");
                asking.join().expect("both were sent");
                wait_for_asked(2);
                assert!(!IS_EARLY.load(Ordering::SeqCst), "it lets go first");
            },
        ) else {
            return;
        };
        let (status, log) = driving.end();
        assert!(status.success(), "{status}");
        assert_eq!(log, "pressed released");
    }

    /// A signal is heard once whenever it comes: in a sequence, between two, or as one starts or
    /// ends.
    #[test]
    fn whenever_it_is_asked_it_hears_once() {
        const TIMES: u32 = 20_000;
        let Some(driving) = drive(
            "by_a_signal::whenever_it_is_asked_it_hears_once",
            |test| Command::new(test),
            |lane| {
                count_each(SIGTERM);
                lane.note("began");
                lane.is_quiet = true;
                let asking = std::thread::spawn(|| {
                    for asked in 1..=TIMES {
                        // SAFETY: a signal to this process, which handles it.
                        unsafe { libc::raise(SIGTERM) };
                        wait_for_asked(asked);
                        // Each at another moment of a sequence, which takes some microseconds.
                        (0..asked % 509).for_each(|_| std::hint::spin_loop());
                    }
                });
                while !asking.is_finished() {
                    match send_guarded(lane, &a_key_held(OsEvent::Pause(Duration::ZERO))) {
                        Ok(()) | Err(Error::AskedToEnd { .. } | Error::PartlySent { .. }) => {}
                        Err(other) => panic!("{other}"),
                    }
                }
                asking.join().expect("each was heard");
                assert_eq!(ASKED.load(Ordering::SeqCst), TIMES);
            },
        ) else {
            return;
        };
        let (status, _) = driving.end();
        assert!(status.success(), "{status}");
    }

    /// The handler that stood before [`count_and_pass_on`], once it is set.
    static PASSED_TO: AtomicUsize = AtomicUsize::new(0);

    extern "C" fn count_and_pass_on(signal: c_int) {
        count(signal);
        let before = PASSED_TO.load(Ordering::SeqCst);
        if before != 0 {
            // SAFETY: the address of the handler `signal` had, which takes this one argument.
            let before: extern "C" fn(c_int) = unsafe { std::mem::transmute(before) };
            before(signal);
        }
    }

    /// Makes [`count_and_pass_on`] what `signal` does, and answers the handler it had.
    fn count_and_pass_on_each(signal: c_int) -> libc::sighandler_t {
        let handler = count_and_pass_on as extern "C" fn(c_int) as libc::sighandler_t;
        // SAFETY: `count_and_pass_on` is async-signal-safe, as is the handler it calls, and takes
        // the one argument it is given.
        unsafe { libc::signal(signal, handler) }
    }

    /// A handler the process sets while a sequence is out, and that passes the signal on to the one
    /// it replaced, hears of each signal once: of one that ends the sequence, and of one after it.
    /// It is the one that stood there before, and that a sequence put back, set again.
    #[test]
    fn a_handler_that_passes_on_hears_once() {
        let Some(driving) = drive(
            "by_a_signal::a_handler_that_passes_on_hears_once",
            |test| Command::new(test),
            |lane| {
                count_and_pass_on_each(SIGTERM);
                lane.is_quiet = true;
                send_guarded(lane, &[]).expect("nothing asks");
                lane.is_quiet = false;
                let log = lane.log.clone();
                let asking = std::thread::spawn(move || {
                    wait_for(&log);
                    PASSED_TO.store(count_and_pass_on_each(SIGTERM), Ordering::SeqCst);
                    // SAFETY: a signal to this process, which handles it.
                    unsafe { libc::raise(SIGTERM) };
                });
                send_guarded(lane, &a_key_held(a_long_pause())).expect_err("asked");
                asking.join().expect("the handler is set");
                lane.note(&format!("asked {}", ASKED.load(Ordering::SeqCst)));
                // SAFETY: a signal to this process, which handles it.
                unsafe { libc::raise(SIGTERM) };
                lane.note(&format!("asked {}", ASKED.load(Ordering::SeqCst)));
            },
        ) else {
            return;
        };
        let (status, log) = driving.end();
        assert!(status.success(), "{status}");
        assert_eq!(log, "pressed released asked 1 asked 2");
    }

    /// A handler set after a sequence that calls the one it read during the sequence hears of a
    /// signal once.
    #[test]
    fn a_handler_that_passes_on_to_what_it_read_hears_once() {
        let Some(driving) = drive(
            "by_a_signal::a_handler_that_passes_on_to_what_it_read_hears_once",
            |test| Command::new(test),
            |lane| {
                let (log, go) = (lane.log.clone(), lane.go.clone());
                let reading = std::thread::spawn(move || {
                    wait_for(&log);
                    let mut read = std::mem::MaybeUninit::<libc::sigaction>::uninit();
                    // SAFETY: a null new action only reads, and fills `read` when it answers 0.
                    let read = unsafe {
                        assert_eq!(
                            libc::sigaction(SIGTERM, std::ptr::null(), read.as_mut_ptr()),
                            0
                        );
                        read.assume_init()
                    };
                    PASSED_TO.store(read.sa_sigaction, Ordering::SeqCst);
                    std::fs::write(&go, "").expect("the file is written");
                });
                send_guarded(lane, &a_key_held(a_blocked_call())).expect("nothing asked");
                reading.join().expect("the handler is read");
                count_and_pass_on_each(SIGTERM);
                // SAFETY: a signal to this process, which handles it.
                unsafe { libc::raise(SIGTERM) };
                lane.note(&format!("asked {}", ASKED.load(Ordering::SeqCst)));
            },
        ) else {
            return;
        };
        let (status, log) = driving.end();
        assert!(status.success(), "{status}");
        assert_eq!(log, "pressed lifted released asked 1");
    }
}

/// The key is let go before a console's event ends the process, and the sequence goes no further.
#[cfg(windows)]
#[test]
fn by_a_console_event_it_lets_go_first() {
    use std::os::windows::process::CommandExt as _;

    use windows::Win32::System::Console::{CTRL_BREAK_EVENT, GenerateConsoleCtrlEvent};
    use windows::Win32::System::Threading::CREATE_NEW_PROCESS_GROUP;

    /// What the system's own handler ends a process with (`STATUS_CONTROL_C_EXIT`).
    const ENDED_BY_THE_CONSOLE: u32 = 0xC000_013A;

    let Some(driving) = drive(
        "by_a_console_event_it_lets_go_first",
        |test| {
            let mut own_group = Command::new(test);
            own_group.creation_flags(CREATE_NEW_PROCESS_GROUP.0);
            own_group
        },
        |lane| {
            let ended = send_guarded(lane, &a_key_held(a_long_pause()));
            // The system ends the process on another thread: no sequence starts before it does.
            let again = send_guarded(lane, &a_key_held(a_long_pause()));
            std::thread::sleep(Duration::from_secs(10));
            panic!("the process outlived its console: {ended:?}, {again:?}");
        },
    ) else {
        return;
    };
    #[expect(
        unsafe_code,
        reason = "sends the driver's process group a console event"
    )]
    // SAFETY: a call on two numbers.
    let sent = unsafe { GenerateConsoleCtrlEvent(CTRL_BREAK_EVENT, driving.process.id()) };
    sent.expect("the console sends its event");
    let (status, log) = driving.end();
    assert_eq!(status.code(), Some(ENDED_BY_THE_CONSOLE.cast_signed()));
    // The second run lets go of nothing before it ends.
    assert!(
        matches!(
            log.as_str(),
            "pressed released" | "pressed released released"
        ),
        "{log}"
    );
}
