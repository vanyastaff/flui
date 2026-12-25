//! What a launch waits on before its app runs, and what a launched app leaves behind when its session
//! or its driver ends, on Unix: nothing it started.

#[cfg(unix)]
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[cfg(unix)]
use flui_driver::protocol::error::HandleKind;
use flui_driver::{Awaited, Driver, Error, Launch};

/// An example's build that outlives its wait is ended, and the launch fails at once as a timeout
/// of a host tool. The build here is asked for no time at all, so it is still running when its
/// wait ends; one waited for to its end instead would fail on the example nobody wrote.
#[test]
fn an_example_build_past_its_wait_ends_the_launch_as_a_host_timeout() {
    let started = Instant::now();
    let launched = Driver::launch(
        Launch::cargo_example("no_such_example")
            .package("flui-driver")
            .build_wait(Duration::ZERO),
    );
    match launched {
        Err(Error::Timeout {
            awaited: Awaited::Host,
            effect: None,
            message,
            ..
        }) => assert!(
            message.contains("cargo build --example no_such_example"),
            "the timeout names the build: {message}"
        ),
        other => panic!("the build was ended at its wait: {other:?}"),
    }
    assert!(
        started.elapsed() < Duration::from_secs(30),
        "the launch ended with the build's wait, not the build: {:?}",
        started.elapsed()
    );
}

/// Whether the process `pid` still runs: one that ended and nobody reaped, as in a container whose
/// first process reaps none, does not.
#[cfg(unix)]
pub(crate) fn is_alive(pid: &str) -> bool {
    let state = if cfg!(target_os = "linux") {
        // A slim container has no `ps`.
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
        stat.rsplit_once(") ").map(|(_, state)| state.to_owned())
    } else {
        let listed = Command::new("ps").args(["-o", "stat=", "-p", pid]).output();
        let listed = listed.expect("the processes are listed").stdout;
        Some(String::from_utf8_lossy(&listed).trim().to_owned())
    };
    state.is_some_and(|state| !state.is_empty() && !state.starts_with('Z'))
}

/// Waits until the process `pid` is gone.
#[cfg(unix)]
pub(crate) fn assert_ends(pid: &str) {
    assert!(!pid.is_empty(), "a process id was written");
    let deadline = Instant::now() + Duration::from_secs(10);
    while is_alive(pid) {
        assert!(
            Instant::now() < deadline,
            "process {pid} outlived what started it"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// What the app started ends with the session, after the app itself exited too. The app here starts
/// a process and never serves its agent: one waits for it, so the session ends at its connect
/// timeout, and the other exits at once.
#[cfg(unix)]
#[test]
fn what_a_launched_app_started_ends_with_its_session() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    for (does, then, connect_wait) in [("waits", "wait", 3), ("exits", "exit 0", 30)] {
        let pid_file = dir.path().join(does);
        let launched = Driver::launch(
            Launch::executable("/bin/sh")
                .arg("-c")
                .arg(format!("sleep 600 & echo $! > \"$0\"; {then}"))
                .arg(&pid_file)
                .connect_wait(Duration::from_secs(connect_wait)),
        );
        let has_ended = matches!(
            launched,
            Err(Error::Gone {
                kind: Some(HandleKind::Process),
                ..
            })
        );
        assert!(launched.is_err(), "the script serves no agent");
        assert_eq!(has_ended, does == "exits", "{does}: {launched:?}");
        let started = std::fs::read_to_string(&pid_file).expect("the app wrote its child's id");
        assert_ends(started.trim());
    }
}

/// A driver that is killed runs nothing of its own any more, and what it launched, with what that
/// started, ends all the same. The driver here is this test in a process of its own.
#[cfg(unix)]
#[test]
fn what_a_killed_driver_launched_ends_with_it() {
    const PIDS: &str = "FLUI_TEST_KILLED_DRIVER";
    if let Some(pids) = std::env::var_os(PIDS) {
        let app = "sleep 600 & echo $$ $! > \"$0.part\"; mv \"$0.part\" \"$0\"; wait";
        let launched = Driver::launch(
            Launch::executable("/bin/sh")
                .arg("-c")
                .arg(app)
                .arg(pids)
                .connect_wait(Duration::from_mins(1)),
        );
        panic!("the driver was not killed: {launched:?}");
    }
    let dir = tempfile::tempdir().expect("a temporary directory");
    let pids = dir.path().join("pids");
    let mut driver = Command::new(std::env::current_exe().expect("the test binary's path"))
        .args([
            "--exact",
            "launch::what_a_killed_driver_launched_ends_with_it",
        ])
        .env(PIDS, &pids)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("the driver starts");
    let deadline = Instant::now() + Duration::from_secs(30);
    let started = loop {
        match std::fs::read_to_string(&pids) {
            Ok(started) => break started,
            Err(_) => assert!(Instant::now() < deadline, "the app never started"),
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    driver.kill().expect("the driver runs");
    driver.wait().expect("the driver ends");
    assert_eq!(started.split_whitespace().count(), 2, "{started}");
    for pid in started.split_whitespace() {
        assert_ends(pid);
    }
}

/// Whoever waits for an app to start stops waiting for it: the launch ends long before its connect wait, and
/// the app with it.
#[cfg(unix)]
#[test]
fn an_interrupt_ends_the_wait_for_an_app_that_starts() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let pid_file = dir.path().join("pid");
    let interrupt = flui_driver::Interrupt::new();
    let started = Instant::now();
    let launched = std::thread::scope(|scope| {
        scope.spawn(|| {
            let is_written =
                || std::fs::read_to_string(&pid_file).is_ok_and(|pid| pid.ends_with('\n'));
            while !is_written() && started.elapsed() < Duration::from_secs(30) {
                std::thread::sleep(Duration::from_millis(10));
            }
            interrupt.raise();
        });
        Driver::launch(
            Launch::executable("/bin/sh")
                .arg("-c")
                .arg("echo $$ > \"$0\"; sleep 600 & wait")
                .arg(&pid_file)
                .connect_wait(Duration::from_mins(5))
                .interruptible(&interrupt),
        )
    });
    assert!(launched.is_err(), "the script serves no agent");
    assert!(started.elapsed() < Duration::from_mins(1), "{launched:?}");
    let pid = std::fs::read_to_string(&pid_file).expect("the app wrote its id");
    assert_ends(pid.trim());
}
