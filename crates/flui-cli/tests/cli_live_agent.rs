//! The counter scenario on a live device: `flui create` a counter app, run it
//! with `flui run --agent`, and through `flui mcp` read its semantics tree,
//! press Increment and read the count go from 0 to 1.
//!
//! One scenario for every device `flui run --device` takes: the desktop it
//! runs on, an Android device or emulator, a browser, an iOS Simulator. It is
//! gated behind `FLUI_CLI_LIVE_DEVICE` (`desktop` or a device id from
//! `flui devices`) because it builds and launches a real application; the
//! nightly platform workflow sets it on each runner. Where FLUI cannot yet
//! drive the device, the scenario fails as that device's entry of
//! `docs/gaps.md` ([`KNOWN_GAPS`]), and fails outright once the entry closes.
//! On an iOS Simulator it then runs the counter without the agent: `flui run`
//! builds it, installs it, launches it and closes its run, and the app has to
//! be running still a while later.
//!
//! On Linux, macOS and Windows a second scenario saves two edits of the counter while it runs and
//! reads the count kept across both reloads.
//!
//! On the desktop another scenario drives the acceptance application
//! (`tests/fixtures/acceptance_app/`) the same way: from its home page to
//! Settings and back, through `flui mcp` alone.
use std::ffi::OsStr;
use std::io::{BufRead as _, BufReader, Read as _, Seek as _, SeekFrom, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant, SystemTime};

use serde_json::{Value, json};
use tempfile::TempDir;

/// The `docs/gaps.md` entry the scenario fails as on a device platform (as
/// `flui devices --json` names it) where FLUI cannot drive an app yet.
const KNOWN_GAPS: &[(&str, &str)] = &[(
    "ios",
    "the-driver-agent-cannot-reach-an-app-in-the-ios-simulator",
)];

/// How long the app may take to build and answer the agent: `run.app.start`
/// comes before the build on the desktop, and a cold build of the counter
/// takes minutes. The job's own timeout bounds a hung one.
const LAUNCH: Duration = Duration::from_mins(45);

/// How long the app may take to show a window with content once it answers,
/// and the count to change after the press.
const SETTLE: Duration = Duration::from_secs(120);

/// How long the counter is watched after its launch on an iOS Simulator: a host that refuses
/// the system, finds no GPU or panics in its first frame ends within it.
const STAYS_UP: Duration = Duration::from_secs(20);

/// How much of a command's output, and of a crash report, a failure of the Simulator run keeps:
/// the end of the first, the beginning of the second.
const REPORT_BYTES: u64 = 16 * 1024;

/// How many crash reports a failure of the Simulator run prints.
const CRASH_REPORTS: usize = 3;

fn flui() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_flui"));
    command.env("NO_COLOR", "1");
    command
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("BUG: crates/flui-cli sits two levels under the workspace root")
        .to_path_buf()
}

/// The platform `flui devices --json` names `device` on, `desktop` for this
/// machine.
fn platform_of(device: &str) -> String {
    let output = flui()
        .args(["--json", "devices"])
        .output()
        .expect("run flui devices");
    let listing = String::from_utf8_lossy(&output.stdout);
    listing
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .find(|event| event["event"] == "device" && event["id"] == device)
        .and_then(|event| event["platform"].as_str().map(str::to_owned))
        .unwrap_or_else(|| panic!("`flui devices` lists no device {device:?}:\n{listing}"))
}

/// The counter project `name` generated against this checkout, with the workspace's
/// lockfile so it builds offline.
fn counter_project(workdir: &Path, name: &str) -> PathBuf {
    let repo_root = repo_root();
    let status = flui()
        .current_dir(&repo_root)
        .env("CARGO_NET_OFFLINE", "true")
        .args(["create", name, "--org", "com.test", "--template", "counter"])
        .args(["--no-check"])
        .arg(format!("--local={}", repo_root.display()))
        .arg("--path")
        .arg(workdir)
        .status()
        .expect("run flui create");
    assert!(status.success(), "flui create failed");
    let project = workdir.join(name);
    std::fs::copy(repo_root.join("Cargo.lock"), project.join("Cargo.lock"))
        .expect("seed the project with the workspace's resolved versions");
    project
}

/// `flui mcp` in `project`, one JSON-RPC request and its reply at a time.
struct Mcp {
    child: Child,
    stdin: std::process::ChildStdin,
    replies: std::io::Lines<BufReader<std::process::ChildStdout>>,
    next_id: u64,
}

impl Mcp {
    /// `flui mcp` in `project`, finding the session file in `target_dir`
    /// when the app builds into one of its own.
    fn start(project: &Path, target_dir: Option<&Path>) -> Self {
        let mut command = flui();
        command
            .current_dir(project)
            .env_remove("FLUI_AGENT_ENDPOINT")
            .env_remove("FLUI_AGENT_TOKEN");
        if let Some(dir) = target_dir {
            command.env("CARGO_TARGET_DIR", dir);
        }
        let mut child = command
            .arg("mcp")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("start flui mcp");
        let stdin = child.stdin.take().expect("BUG: stdin is piped");
        let replies = BufReader::new(child.stdout.take().expect("BUG: stdout is piped")).lines();
        Self {
            child,
            stdin,
            replies,
            next_id: 1,
        }
    }

    /// The text of the tool's result, or the error it reported.
    fn call(&mut self, name: &str, arguments: Value) -> Result<String, String> {
        let id = self.next_id;
        self.next_id += 1;
        let request = json!({ "jsonrpc": "2.0", "id": id, "method": "tools/call",
                              "params": { "name": name, "arguments": arguments } });
        writeln!(self.stdin, "{request}").expect("write to flui mcp");
        let line = self
            .replies
            .next()
            .expect("flui mcp replied")
            .expect("read from flui mcp");
        let reply: Value = serde_json::from_str(&line).expect("flui mcp replies in JSON");
        let text = reply["result"]["content"][0]["text"]
            .as_str()
            .map_or_else(|| reply.to_string(), str::to_owned);
        if reply["result"]["isError"] == false {
            Ok(text)
        } else {
            Err(text)
        }
    }

    /// The window's semantics tree, retried until `found` picks something
    /// out of it or [`SETTLE`] passes, failing at once when `flui run`
    /// reports the app ended.
    fn read_until<T>(
        &mut self,
        run: &mpsc::Receiver<Value>,
        what: &str,
        found: impl Fn(&Value) -> Option<T>,
    ) -> T {
        let deadline = Instant::now() + SETTLE;
        loop {
            assert_running(run, what);
            let last = match self.call("flui_read", json!({})) {
                Ok(text) => {
                    let tree: Value = serde_json::from_str(&text).expect("the tree is JSON");
                    if let Some(found) = found(&tree) {
                        return found;
                    }
                    text
                }
                Err(error) => error,
            };
            assert!(
                Instant::now() < deadline,
                "no {what} within {SETTLE:?}; the last read: {last}"
            );
            std::thread::sleep(Duration::from_millis(500));
        }
    }
}

impl Drop for Mcp {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// A running `flui perf record`. Dropped before its steps finished, on a failed step, it is
/// killed: closing its input would stop the span and append a record of the failed steps,
/// which later nights would read as history.
struct Recorder(Option<std::process::Child>);

impl Recorder {
    /// The steps finished: the end of input stops the span and the record is appended.
    fn finish(mut self) -> std::process::ExitStatus {
        let mut child = self.0.take().expect("BUG: a recorder finishes once");
        drop(child.stdin.take());
        child.wait().expect("flui perf record ends")
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        if let Some(mut child) = self.0.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}
/// `flui run` and everything it launched: the `cargo run` under it and the
/// app under that. Dropping it, on success or on a failed assertion, stops
/// the whole tree: Ctrl-C first, so `flui run` stops the app the way a
/// developer's Ctrl-C does (an Android session force-stops its package),
/// then a kill of whatever is left.
struct Session {
    child: Child,
}

impl Session {
    fn spawn(mut command: Command) -> Self {
        // Its own process group, so the interrupt reaches the tree and not
        // the test runner.
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        Self {
            child: command.spawn().expect("start flui run"),
        }
    }

    /// Waits up to `within` for `flui run` to end.
    #[cfg(unix)]
    fn wait_up_to(&mut self, within: Duration) {
        let deadline = Instant::now() + within;
        while Instant::now() < deadline {
            if !matches!(self.child.try_wait(), Ok(None)) {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        #[cfg(unix)]
        {
            use rustix::process::{Pid, Signal, kill_process_group};
            let group = Pid::from_child(&self.child);
            let _ = kill_process_group(group, Signal::INT);
            self.wait_up_to(Duration::from_secs(15));
            // The app and `cargo run` share the group; whatever outlived
            // the interrupt goes now.
            let _ = kill_process_group(group, Signal::KILL);
        }
        // No console interrupt reaches one process tree on Windows; the
        // tree is killed whole.
        #[cfg(windows)]
        {
            let _ = Command::new("taskkill")
                .args(["/T", "/F", "/PID"])
                .arg(self.child.id().to_string())
                .output();
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Fails the scenario if `flui run` reported, since the last look, that the
/// app ended or the run failed: waiting longer for `what` cannot help.
fn assert_running(run: &mpsc::Receiver<Value>, what: &str) {
    while let Ok(event) = run.try_recv() {
        if matches!(event["event"].as_str(), Some("run.app.exit" | "error")) {
            panic!("the app ended before the {what}: {event}");
        }
        // A failed build leaves `flui run` watching for an edit no scenario makes.
        assert!(
            !(event["event"] == "run.build.done" && event["ok"] == false),
            "the app failed to build before the {what}: {event}"
        );
    }
}

/// Every node of `tree`, depth first.
fn nodes(tree: &Value) -> Vec<&Value> {
    fn walk<'a>(node: &'a Value, into: &mut Vec<&'a Value>) {
        into.push(node);
        for child in node["children"].as_array().into_iter().flatten() {
            walk(child, into);
        }
    }
    let mut all = Vec::new();
    for root in tree["roots"].as_array().into_iter().flatten() {
        walk(root, &mut all);
    }
    all
}

/// Whether `node` or a node under it is named `name`.
fn names(node: &Value, name: &str) -> bool {
    node["name"] == name
        || node["value"] == name
        || node["children"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|child| names(child, name))
}

/// The count the counter shows: the one node named with a number alone.
fn count(tree: &Value) -> Option<u64> {
    nodes(tree).into_iter().find_map(|node| {
        let label = node["name"].as_str().or(node["value"].as_str())?;
        label.parse::<u64>().ok()
    })
}

/// How `flui run` treats the project's edits.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Edits {
    /// `--no-hot-reload`: an edit does nothing to the running app.
    Ignored,
    /// The default: each saved edit reloads the app.
    Reloaded,
}

/// `flui run --agent --device <device>` in `project`, its JSON events on the
/// returned channel, and whether the app started, with the events before its start: an `Err`
/// carries the message `flui run` reported instead. `edits` says what a saved edit does,
/// and `env` sets each variable named with a value in the run's environment and removes each one
/// named with none. The channel comes first, so bound in this order it drops
/// after the run on every exit and still takes the run's last events while
/// the run stops (locals drop in reverse order).
fn launch(
    project: &Path,
    device: &str,
    edits: Edits,
    env: &[(&str, Option<&OsStr>)],
) -> (mpsc::Receiver<Value>, Session, Result<Vec<Value>, String>) {
    let mut command = flui();
    command
        .current_dir(project)
        .env("CARGO_NET_OFFLINE", "true")
        // Only `env` turns images off, whatever the shell set.
        .env_remove("FLUI_RUN_IMAGES")
        .args(["--json", "run", "--agent"]);
    if edits == Edits::Ignored {
        command.arg("--no-hot-reload");
    }
    command
        .arg("--device")
        .arg(device)
        .stdin(Stdio::null())
        .stdout(Stdio::piped());
    for (key, value) in env {
        match value {
            Some(value) => command.env(key, value),
            None => command.env_remove(key),
        };
    }
    let (events, received) = mpsc::channel::<Value>();
    let mut run = Session::spawn(command);
    let stdout = run.child.stdout.take().expect("BUG: stdout is piped");
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            eprintln!("flui run: {line}");
            if let Ok(event) = serde_json::from_str::<Value>(&line)
                && events.send(event).is_err()
            {
                break;
            }
        }
    });
    let mut before = Vec::new();
    let started = loop {
        let Ok(event) = received.recv() else {
            break Err("flui run ended before the app started".to_owned());
        };
        match event["event"].as_str() {
            Some("run.app.start" | "run.android.start" | "run.web.open") => break Ok(before),
            Some("error") => break Err(event["message"].to_string()),
            // A failed build leaves `flui run` watching for an edit no scenario makes.
            Some("run.build.done") if event["ok"] == false => {
                break Err(format!("the app failed to build: {event}"));
            }
            _ => before.push(event),
        }
    };
    (received, run, started)
}

/// `flui mcp` in `project`, once the app it runs answers through its agent.
/// `target_dir` is the one the app was launched to build into, if any.
fn connect(project: &Path, target_dir: Option<&Path>, run: &mpsc::Receiver<Value>) -> Mcp {
    let mut mcp = Mcp::start(project, target_dir);
    // The app builds and starts; it answers once it serves its agent.
    let deadline = Instant::now() + LAUNCH;
    while let Err(error) = mcp.call("flui_windows", json!({})) {
        assert_running(run, "answer from the app's agent");
        assert!(
            Instant::now() < deadline,
            "the app's agent did not answer within {LAUNCH:?}: {error}"
        );
        std::thread::sleep(Duration::from_secs(2));
    }
    mcp
}

/// The handle of the button named `name` that accepts `invoke`.
fn button(tree: &Value, name: &str) -> Option<String> {
    nodes(tree)
        .into_iter()
        .find(|node| {
            node["role"] == "button"
                && node["actions"]
                    .as_array()
                    .is_some_and(|actions| actions.iter().any(|action| action == "invoke"))
                && names(node, name)
        })
        .and_then(|node| node["id"].as_str().map(str::to_owned))
}

/// Runs `command` to its end or for `within`, whichever is shorter, and returns the end of what
/// it wrote to both streams. A command still running at its deadline is killed, and what is
/// returned says so: a CoreSimulator tool can outlive its work.
fn output_within(command: &mut Command, within: Duration) -> String {
    written_within(command, within).unwrap_or_else(|error| format!("(not run: {error})"))
}

/// [`output_within`], or why the command did not start or its output was not read.
fn written_within(command: &mut Command, within: Duration) -> std::io::Result<String> {
    let mut written = tempfile::tempfile()?;
    let mut child = command
        .stdin(Stdio::null())
        .stdout(written.try_clone()?)
        .stderr(written.try_clone()?)
        .spawn()?;
    let deadline = Instant::now() + within;
    let mut note = "";
    while matches!(child.try_wait(), Ok(None)) {
        if Instant::now() >= deadline {
            let _ = child.kill();
            note = "\n(still running at its deadline, killed)";
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let _ = child.wait();
    let length = written.metadata()?.len();
    written.seek(SeekFrom::Start(length.saturating_sub(REPORT_BYTES)))?;
    let mut end = Vec::new();
    written.take(REPORT_BYTES).read_to_end(&mut end)?;
    Ok(format!("{}{note}", String::from_utf8_lossy(&end)))
}

/// Ends the app `flui run` launches on a Simulator, on every exit of the scenario. It is built
/// before the run: a run that fails after its launch leaves the app up.
struct LaunchedOnSimulator<'a> {
    udid: &'a str,
    bundle: &'a str,
}

impl Drop for LaunchedOnSimulator<'_> {
    fn drop(&mut self) {
        // `simctl terminate` answers at once, also for an app that is not running.
        let _ = output_within(
            Command::new("xcrun").args(["simctl", "terminate", self.udid, self.bundle]),
            Duration::from_secs(15),
        );
    }
}

/// The crash reports written to `directory` since `since`, the newest [`CRASH_REPORTS`] of
/// them, each cut to its beginning: where a report names the exception, the termination and
/// the thread that crashed.
fn crash_reports(directory: &Path, since: SystemTime) -> String {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return format!("(no {})", directory.display());
    };
    let mut written = entries
        .flatten()
        .filter_map(|entry| {
            let modified = entry.metadata().ok()?.modified().ok()?;
            (modified >= since).then(|| (modified, entry.path()))
        })
        .collect::<Vec<(SystemTime, PathBuf)>>();
    written.sort();
    let reports = written
        .iter()
        .rev()
        .take(CRASH_REPORTS)
        .map(|(_, path)| {
            let mut beginning = Vec::new();
            let read = std::fs::File::open(path)
                .and_then(|report| report.take(REPORT_BYTES).read_to_end(&mut beginning));
            match read {
                Ok(_) => format!(
                    "{}:\n{}\n",
                    path.display(),
                    String::from_utf8_lossy(&beginning)
                ),
                Err(error) => format!("{}: not read: {error}\n", path.display()),
            }
        })
        .collect::<String>();
    if reports.is_empty() {
        return format!("(none in {})", directory.display());
    }
    reports
}

/// What a Simulator tells of the process `pid` of `bundle` that ended: the device's log of it
/// and of its bundle, what the app writes when `simctl` launches it once more with its console
/// attached, and the crash reports the host wrote since `since`.
fn why_the_app_ended(udid: &str, bundle: &str, pid: u64, since: SystemTime) -> String {
    // Read first, so that its end is the first process's and not the second launch's.
    let log = output_within(
        Command::new("xcrun")
            .args(["simctl", "spawn", udid, "log", "show", "--last", "5m"])
            .args(["--style", "compact", "--predicate"])
            .arg(format!(
                "processID == {pid} OR eventMessage CONTAINS \"{bundle}\""
            )),
        Duration::from_secs(90),
    );
    let console = output_within(
        Command::new("xcrun")
            .args(["simctl", "launch", "--console"])
            .args(["--terminate-running-process", udid, bundle]),
        STAYS_UP + Duration::from_secs(10),
    );
    // Last: a report is written some seconds after its process ends. macOS writes the report
    // of a Simulator's process where it writes those of the host's own.
    let reports = std::env::var_os("HOME").map_or_else(
        || "(HOME is not set)".to_owned(),
        |home| {
            crash_reports(
                &Path::new(&home).join("Library/Logs/DiagnosticReports"),
                since,
            )
        },
    );
    format!(
        "the device's log of process {pid} and of {bundle}:\n{log}\n\n\
         launched once more under `simctl launch --console`:\n{console}\n\n\
         crash reports of the host since the run began:\n{reports}"
    )
}

/// What the open gap leaves of the scenario on an iOS Simulator: `flui run` without the agent
/// builds the counter, installs it and launches it as `bundle`, closes its run, and the app is
/// still running [`STAYS_UP`] later. An app that ended fails the scenario with what the
/// Simulator tells of it ([`why_the_app_ended`]).
fn the_counter_stays_up_on_the_simulator(project: &Path, udid: &str, bundle: &str) {
    let began = SystemTime::now();
    let _launched = LaunchedOnSimulator { udid, bundle };
    let output = flui()
        .current_dir(project)
        .env("CARGO_NET_OFFLINE", "true")
        .args(["--json", "run", "--no-hot-reload", "--device", udid])
        .stdin(Stdio::null())
        .stderr(Stdio::inherit())
        .output()
        .expect("run flui run");
    let ran = Instant::now();
    let printed = String::from_utf8_lossy(&output.stdout);
    eprintln!("flui run: {printed}");
    assert!(
        output.status.success(),
        "flui run failed on the Simulator {udid}"
    );
    let events = printed
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .collect::<Vec<Value>>();
    let launched_at = events
        .iter()
        .position(|event| event["event"] == "run.ios.start")
        .expect("flui run reports run.ios.start once the app is launched");
    let started = &events[launched_at];
    assert_eq!(started["device"], udid, "the device launched on: {started}");
    assert_eq!(started["bundle"], bundle, "the app launched: {started}");
    let pid = started["pid"]
        .as_u64()
        .filter(|pid| *pid != 0)
        .unwrap_or_else(|| panic!("run.ios.start names no process: {started}"));
    let stop = events[launched_at..]
        .iter()
        .find(|event| event["event"] == "run.stop")
        .expect("run.stop closes the run after its launch");
    assert_eq!(stop["interrupted"], false, "{stop}");
    loop {
        // A Simulator's app is a process of this Mac, which signal 0 finds while it runs.
        let running = Command::new("kill")
            .args(["-0", &pid.to_string()])
            .stderr(Stdio::null())
            .status()
            .expect("run kill -0");
        let watched = ran.elapsed();
        assert!(
            running.success(),
            "the counter (process {pid}) ended within {watched:?} of its run on {udid}, before \
             its {STAYS_UP:?}\n{}",
            why_the_app_ended(udid, bundle, pid, began)
        );
        if watched >= STAYS_UP {
            break;
        }
        std::thread::sleep(Duration::from_secs(1));
    }
}
#[test]
fn an_agent_presses_the_counter_on_a_live_device() {
    let Ok(device) = std::env::var("FLUI_CLI_LIVE_DEVICE") else {
        eprintln!(
            "skipping an_agent_presses_the_counter_on_a_live_device: set FLUI_CLI_LIVE_DEVICE \
             to `desktop` or a device id from `flui devices` to run it on that device"
        );
        return;
    };
    let platform = platform_of(&device);
    let known_gap = KNOWN_GAPS
        .iter()
        .find(|(on, _)| *on == platform)
        .map(|&(_, gap)| gap);
    let workdir = TempDir::new().expect("scaffold workdir");
    let project = counter_project(workdir.path(), "flui_live_agent");

    // Dropped last, after `mcp`: on every exit, a failed assertion included.
    let (received, _run, started) = launch(&project, &device, Edits::Ignored, &[]);

    if let Some(gap) = known_gap {
        match started {
            Err(message) if message.contains(&format!("docs/gaps.md#{gap}")) => {
                eprintln!("expected failure: docs/gaps.md#{gap} is open on {platform}");
                // The refusal comes before any build, so the rest of what the device does is
                // run without the agent.
                if platform == "ios" {
                    // `com.test` and the project's name, as an Apple bundle identifier.
                    the_counter_stays_up_on_the_simulator(
                        &project,
                        &device,
                        "com.test.flui-live-agent",
                    );
                }
                return;
            }
            Err(message) => panic!("the scenario failed as {message}, expected docs/gaps.md#{gap}"),
            Ok(_) => panic!(
                "docs/gaps.md#{gap} is closed on {platform}: remove it from KNOWN_GAPS and \
                 update the entry"
            ),
        }
    }
    started.unwrap_or_else(|message| panic!("{message}"));

    let mut mcp = connect(&project, None, &received);
    let increment = mcp.read_until(&received, "Increment button with a count of 0", |tree| {
        (count(tree) == Some(0)).then(|| button(tree, "Increment"))?
    });
    mcp.call(
        "flui_act",
        json!({ "element": increment, "action": "invoke" }),
    )
    .unwrap_or_else(|error| panic!("pressing Increment failed: {error}"));
    mcp.read_until(&received, "count of 1", |tree| {
        (count(tree) == Some(1)).then_some(())
    });
}

/// `RUSTC_WRAPPER` set empty, which names no rustc wrapper for a run whatever the host's
/// environment or cargo configuration names, so that an edit of the sources runs the image's
/// recorded compile.
fn no_rustc_wrapper() -> (&'static str, Option<&'static OsStr>) {
    ("RUSTC_WRAPPER", Some(OsStr::new("")))
}

/// How long a saved edit may take to reach the running app: an image of the library is built
/// against the development dylib the run built at its start.
const RELOAD: Duration = Duration::from_mins(10);

/// The next `run.reload` report on `run`, failing when the app ends first or none comes within
/// [`RELOAD`].
fn next_reload(run: &mpsc::Receiver<Value>, what: &str) -> Value {
    next_reload_after(run, what).1
}

/// The events `run` reported before its next `run.reload`, and that report, failing as
/// [`next_reload`] does.
fn next_reload_after(run: &mpsc::Receiver<Value>, what: &str) -> (Vec<Value>, Value) {
    let deadline = Instant::now() + RELOAD;
    let mut before = Vec::new();
    loop {
        let event = run
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .unwrap_or_else(|_| panic!("no reload of {what} within {RELOAD:?}"));
        match event["event"].as_str() {
            Some("run.reload") => return (before, event),
            Some("run.app.exit" | "error") => panic!("the app ended before {what}: {event}"),
            _ => before.push(event),
        }
    }
}

/// Whether some node of `tree` is named `label`.
fn shows(tree: &Value, label: &str) -> bool {
    nodes(tree)
        .into_iter()
        .any(|node| node["name"] == label || node["value"] == label)
}

/// A module the scenario of two images adds to the counter. A render object of the application's
/// own states its size in its layout, under a semantics node the agent reads its bounds from: an
/// edit of that size is a body edit, its image adopts the element and moves the render object
/// behind the image's code (ADR-0394 §2), so the next layout runs the new size. A stateful view
/// a macro declares inside a body holds a state of a size the invocation states: an edit of that
/// size is a body edit too, and the adopt is refused by the element's size (§3, guard 3).
const SWATCH: &str = r#"//! A render object of the application's own.

use flui::geometry::Size;
use flui::prelude::*;
use flui::rendering::{
    BoxConstraints, BoxDryLayoutContext, BoxLayoutContext, BoxParentData, BoxProtocol, Leaf,
    PaintContext, RenderBox, RenderResult, RenderUpdateImpact,
};
use flui::view::{BoxedView, RenderObjectContext, RenderView};
use flui::widgets::Semantics;

#[derive(Debug, flui::foundation::inspect::Inspect)]
pub struct SwatchBox;

impl RenderBox for SwatchBox {
    type Arity = Leaf;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Leaf, BoxParentData>,
    ) -> RenderResult<Size> {
        Ok(ctx.constrain(Size::new(24.0, 16.0)))
    }

    fn compute_dry_layout(
        &self,
        constraints: BoxConstraints,
        _ctx: &mut BoxDryLayoutContext<'_>,
    ) -> RenderResult<Size> {
        Ok(constraints.constrain(Size::new(24.0, 16.0)))
    }

    fn paint(&self, _ctx: &mut PaintContext<'_, Leaf>) {}
}

#[derive(Clone)]
pub struct SwatchView;

impl RenderView for SwatchView {
    type Protocol = BoxProtocol;
    type RenderObject = SwatchBox;

    fn create_render_object(&self, _: &RenderObjectContext<'_>) -> SwatchBox {
        SwatchBox
    }

    fn update_render_object(
        &self,
        _: &RenderObjectContext<'_>,
        _: &mut SwatchBox,
    ) -> RenderUpdateImpact {
        RenderUpdateImpact::NONE
    }
}

flui::view::impl_render_view!(SwatchView);

/// The swatch under a node of its own, named `Swatch`.
pub fn swatch() -> Semantics {
    Semantics::new()
        .container(true)
        .label("Swatch")
        .child(SwatchView)
}

/// Declares a stateful view `$view` whose state `$state` holds `$bytes` bytes.
macro_rules! padded {
    ($view:ident, $state:ident, $bytes:expr) => {
        #[derive(Clone, StatefulView)]
        pub struct $view;

        pub struct $state {
            bytes: [u8; $bytes],
        }

        impl StatefulView for $view {
            type State = $state;

            fn create_state(&self, _ctx: &dyn LifecycleContext) -> $state {
                $state { bytes: [0; $bytes] }
            }
        }

        impl ViewState<$view> for $state {
            fn build(&self, _view: &$view, _ctx: &dyn BuildContext) -> impl IntoView {
                Text::new(format!("{} bytes", self.bytes.len()))
            }
        }
    };
}

/// A view declared inside this body: the invocation's tokens hold no item keyword, so an edit of
/// its size is an edit of the body. The type has no name outside it, so it leaves erased.
pub fn padded() -> BoxedView {
    padded!(PaddedView, PaddedState, 4);
    BoxedView::new(PaddedView)
}
"#;

/// The width of the node named `Swatch`, in the surface's pixels.
fn swatch_width(tree: &Value) -> Option<f64> {
    nodes(tree)
        .into_iter()
        .find(|node| node["name"] == "Swatch")?["surface_rect"]["width"]
        .as_f64()
}

/// A `flui create` counter keeps its count across two edits on the desktops: each saved edit
/// of its library is built as an image the running app loads, and the element tree adopts it
/// with its `State`, so the label changes and the count the button raised stays (ADR-0394). A
/// third image changes the size the application's own render object lays out at (`SWATCH`): its
/// render object runs the new code.
/// A fourth doubles the state of a view a macro declares in a body: placement reads it as a body
/// edit, and the element's size refuses its adopt, which the app raises to a restart. A fifth
/// edit adds a field to the state, which loads its image at a restart: the entry runs
/// again and the count starts over (ADR-0393 §4). Run where `FLUI_CLI_LIVE_DEVICE` is
/// `desktop`.
#[test]
fn an_edited_counter_keeps_its_count_across_two_images() {
    const TEST: &str = "an_edited_counter_keeps_its_count_across_two_images";
    if !on_the_desktop(TEST) {
        return;
    }
    let workdir = TempDir::new().expect("scaffold workdir");
    let project = counter_project(workdir.path(), "flui_two_images");
    let lib = project.join("src/lib.rs");
    let swatch = project.join("src/swatch.rs");
    std::fs::write(&swatch, SWATCH).expect("write the swatch module");
    let counter = std::fs::read_to_string(&lib).expect("read the counter's library");
    let with_swatch = counter
        .replacen(
            "use flui::widgets::SafeArea;\n",
            "use flui::widgets::SafeArea;\n\nmod swatch;\n",
            1,
        )
        .replacen(
            "                    SizedBox::height(16.0),\n                    Text::new(count",
            "                    swatch::swatch(),\n                    swatch::padded(),\n                    SizedBox::height(16.0),\n                    Text::new(count",
            1,
        );
    assert!(
        with_swatch.contains("mod swatch;") && with_swatch.contains("swatch::swatch(),"),
        "the counter shows the swatch"
    );
    std::fs::write(&lib, with_swatch).expect("save the counter with its swatch");
    // A rustc wrapper the host names (an `sccache`) builds every image through cargo; an empty one
    // names none, over the environment and cargo's configuration alike.
    let (received, _run, started) =
        launch(&project, "desktop", Edits::Reloaded, &[no_rustc_wrapper()]);
    started.unwrap_or_else(|message| panic!("{message}"));

    let mut mcp = connect(&project, None, &received);
    let increment = mcp.read_until(&received, "Increment button with a count of 0", |tree| {
        (count(tree) == Some(0)).then(|| button(tree, "Increment"))?
    });
    mcp.call(
        "flui_act",
        json!({ "element": increment, "action": "invoke" }),
    )
    .unwrap_or_else(|error| panic!("pressing Increment failed: {error}"));
    mcp.read_until(&received, "count of 1", |tree| {
        (count(tree) == Some(1)).then_some(())
    });

    let mut label = "You have pushed the button this many times:".to_owned();
    for edited in ["Pushed so far:", "Pressed so far:"] {
        let source = std::fs::read_to_string(&lib).expect("read the counter's library");
        assert!(source.contains(&label), "the library shows {label:?}");
        std::fs::write(&lib, source.replacen(&label, edited, 1)).expect("save the edit");
        let (before, reload) = next_reload_after(&received, edited);
        // The start's build through cargo recorded the image's compile, and each edit of the
        // sources runs it again without cargo (ADR-0394 §1).
        assert_eq!(
            before
                .iter()
                .filter(|event| event["event"] == "run.image")
                .collect::<Vec<&Value>>(),
            [&json!({ "event": "run.image", "cargo": false })],
            "the edit's image is built by the recorded compile: {before:?}"
        );
        assert_eq!(
            reload["reason"],
            json!({ "kind": "bodies", "file": "src/lib.rs" }),
            "the report is the edit's: {reload}"
        );
        assert_eq!(
            reload["outcome"],
            json!({ "applied": { "tier": "reassemble" } }),
            "an edit of `build` is reassembled, and the report names no view behind and no \
             changed body kept state runs: {reload}"
        );
        mcp.read_until(
            &received,
            &format!("{edited:?} with the count of 1"),
            |tree| (shows(tree, edited) && count(tree) == Some(1)).then_some(()),
        );
        label = edited.to_owned();
    }

    // The swatch's layout states a size twice as wide: the render object adopted with its element
    // lays out with the new image's code, so its node is twice as wide, and the count stays.
    let narrow = mcp.read_until(&received, "the swatch's width", swatch_width);
    assert!(
        narrow >= 1.0,
        "the swatch is laid out with a width, read {narrow}"
    );
    let source = std::fs::read_to_string(&swatch).expect("read the swatch module");
    assert_eq!(
        source.matches("24.0").count(),
        2,
        "the swatch states its width twice"
    );
    std::fs::write(&swatch, source.replace("24.0", "48.0")).expect("save the edit");
    let reload = next_reload(&received, "the swatch's width");
    assert_eq!(
        reload["reason"],
        json!({ "kind": "bodies", "file": "src/swatch.rs" }),
        "the report is the edit's: {reload}"
    );
    assert_eq!(
        reload["outcome"],
        json!({ "applied": { "tier": "reassemble" } }),
        "an edit of `perform_layout` is reassembled, and the render object's element is not \
         behind: {reload}"
    );
    mcp.read_until(
        &received,
        &format!("a swatch twice {narrow} wide with the count of 1"),
        |tree| {
            let wide = swatch_width(tree)?;
            ((wide - 2.0 * narrow).abs() <= 1.0 && count(tree) == Some(1)).then_some(())
        },
    );

    // The view `padded!` declares in a body gets a state twice as large. Placement reads the edit
    // as one of bodies, but the element's size differs between the two images: its adopt is
    // refused (ADR-0394 §3, guard 3), the reassemble names it behind, and the app raises it to a
    // restart, which composes the application again with the count at 0.
    let source = std::fs::read_to_string(&swatch).expect("read the swatch module");
    let declared = "padded!(PaddedView, PaddedState, 4);";
    assert!(
        source.contains(declared),
        "the swatch module declares the padded view"
    );
    std::fs::write(
        &swatch,
        source.replacen(declared, "padded!(PaddedView, PaddedState, 8);", 1),
    )
    .expect("save the edit");
    let reload = next_reload(&received, "the padded view's state");
    assert_eq!(
        reload["reason"],
        json!({ "kind": "bodies", "file": "src/swatch.rs" }),
        "the edit is in a body: {reload}"
    );
    assert_eq!(
        reload["outcome"]["applied"]["tier"], "reassemble",
        "the image is reassembled before the refusal raises it: {reload}"
    );
    assert!(
        reload["outcome"].to_string().contains("PaddedView"),
        "the refused view is behind: {reload}"
    );
    mcp.read_until(
        &received,
        "the padded view's 8 bytes with the count of 0",
        |tree| (shows(tree, "8 bytes") && count(tree) == Some(0)).then_some(()),
    );

    // A field added to the state is a shape edit (ADR-0393 §2): the image is loaded at a
    // restart, which runs its entry and composes a new application, so the count starts over.
    let edited = "Pushed since the restart:";
    let source = std::fs::read_to_string(&lib).expect("read the counter's library");
    let reshaped = source
        .replacen(&label, edited, 1)
        .replacen(
            "    count: Signal<usize>,\n}",
            "    count: Signal<usize>,\n    pub step: u8,\n}",
            1,
        )
        .replacen(
            "count: ctx.signal(0),",
            "count: ctx.signal(0),\n            step: 1,",
            1,
        );
    assert!(
        reshaped.contains("pub step: u8") && reshaped.contains("step: 1,"),
        "the counter's state takes the new field"
    );
    std::fs::write(&lib, reshaped).expect("save the edit");
    let reload = next_reload(&received, edited);
    assert_eq!(
        reload["reason"]["kind"], "shape",
        "the report is the edit's: {reload}"
    );
    assert_eq!(
        reload["outcome"]["applied"]["tier"], "restart",
        "a changed state is restarted in the process: {reload}"
    );
    mcp.read_until(
        &received,
        &format!("{edited:?} with the count of 0"),
        |tree| (shows(tree, edited) && count(tree) == Some(0)).then_some(()),
    );
}

/// The acceptance application (`tests/fixtures/acceptance_app/`) as a
/// project of its own: the counter's manifest with the facade's `material`
/// and `serde` features and the application's codec, and the fixture's
/// `app.rs` as its library, launched with its documents under the storage
/// directory `storage` instead of the fixture's own. `name` is its package.
fn acceptance_project(workdir: &Path, name: &str, storage: &str) -> PathBuf {
    let project = counter_project(workdir, name);
    let manifest_path = project.join("Cargo.toml");
    let text = std::fs::read_to_string(&manifest_path).expect("read the project manifest");
    let mut manifest = text
        .parse::<toml::Table>()
        .expect("the generated manifest is TOML");
    let dependencies = manifest
        .get_mut("dependencies")
        .and_then(toml::Value::as_table_mut)
        .expect("BUG: the counter template declares dependencies");
    let facade = dependencies
        .get_mut("flui")
        .and_then(toml::Value::as_table_mut)
        .expect("BUG: a local project names the facade by a table");
    facade.insert(
        "features".to_owned(),
        toml::Value::Array(vec![
            toml::Value::from("material"),
            toml::Value::from("serde"),
        ]),
    );
    let mut serde = toml::Table::new();
    serde.insert("version".to_owned(), toml::Value::from("1"));
    serde.insert(
        "features".to_owned(),
        toml::Value::Array(vec![toml::Value::from("derive")]),
    );
    dependencies.insert("serde".to_owned(), toml::Value::Table(serde));
    dependencies.insert("serde_json".to_owned(), toml::Value::from("1"));
    std::fs::write(
        &manifest_path,
        toml::to_string(&manifest).expect("serialize the project manifest"),
    )
    .expect("write the project manifest");

    let source = project.join("src");
    std::fs::copy(
        repo_root().join("tests/fixtures/acceptance_app/app.rs"),
        source.join("app.rs"),
    )
    .expect("copy the acceptance application");
    std::fs::write(
        source.join("lib.rs"),
        "//! The acceptance application, run by `src/main.rs`.\n\n\
         #[allow(dead_code, reason = \"the headless rows use the rest\")]\npub mod app;\n",
    )
    .expect("write the library root");
    std::fs::write(
        source.join("main.rs"),
        format!(
            "use {name}::app;\n\n\
             fn main() -> Result<(), flui::LaunchError> {{\n    \
             let dir = flui::platform::AppDataDir::try_new({storage:?})\n        \
             .expect(\"BUG: the scenario's storage directory name is valid\");\n    \
             let config = flui::app::AppConfig::new().storage_dir(dir);\n    \
             flui::Application::new()\n        .config(config)\n        .run(app::AcceptanceApp::new(app::Faults::NONE))\n}}\n"
        ),
    )
    .expect("write the launcher");
    project
}

/// The development dylib of a project with every official package and every facade feature that
/// links one fits a Windows DLL (ADR-0096 §4): `flui run` reports its export count, which stays
/// within the budget, so the run reloads by images and does not fall back to the static build.
/// Fails if the count is over the budget or never reported. The count is a PE export table's,
/// so the scenario runs on Windows.
#[test]
fn the_dylib_of_every_official_package_fits_a_windows_dll() {
    const TEST: &str = "the_dylib_of_every_official_package_fits_a_windows_dll";
    /// `EXPORT_BUDGET` in `crates/flui-cli/src/commands/run/dev_dylib.rs`.
    const EXPORT_BUDGET: u64 = 55_000;
    if !on_the_desktop(TEST) {
        return;
    }
    if !cfg!(windows) {
        eprintln!("skipping {TEST}: it reads a PE export table, which only Windows links");
        return;
    }
    let workdir = TempDir::new().expect("scaffold workdir");
    let project = counter_project(workdir.path(), "flui_every_package");
    let manifest = project.join("Cargo.toml");
    let written = std::fs::read_to_string(&manifest).expect("read the counter's manifest");
    let facade_features = "features = [\"webgl2\"]";
    assert_eq!(
        written.matches(facade_features).count(),
        1,
        "the counter names the facade's features once"
    );
    let devtools = repo_root().join("packages/flui-devtools");
    let every_package = written
        .replacen(
            facade_features,
            "features = [\"webgl2\", \"material\", \"material-icons\", \"cupertino\", \
             \"cupertino-icons\", \"system\", \"http\", \"images\", \"single-instance\"]",
            1,
        )
        .replacen(
            "[dependencies]\n",
            &format!(
                "[dependencies]\nflui-devtools = {{ path = '{}' }}\n",
                devtools.display()
            ),
            1,
        );
    assert_ne!(every_package, written, "the manifest names every package");
    std::fs::write(&manifest, every_package).expect("write the manifest");

    let (_received, _run, started) = launch(&project, "desktop", Edits::Reloaded, &[]);
    let before = started.unwrap_or_else(|message| panic!("{message}"));
    let exports = before
        .iter()
        .find(|event| event["event"] == "run.dylib")
        .and_then(|event| event["exports"].as_u64())
        .unwrap_or_else(|| panic!("no `run.dylib` event before the app started: {before:?}"));
    eprintln!("{TEST}: the development dylib exports {exports} symbols");
    assert!(exports > 0, "the count read the export table");
    assert!(
        exports <= EXPORT_BUDGET,
        "the dylib exports {exports} symbols, over the budget of {EXPORT_BUDGET}"
    );
}

/// Times two edits of a counter's label on the desktop, as the static build restarts the process
/// (`FLUI_RUN_IMAGES=0`) and as images reload it, and prints each one's time from the save to the
/// reload's outcome: the measurement ADR-0096 §2 asks of a host that builds images, read from the
/// job that runs it alone on its runner. It asserts no ratio, since a runner's speed differs from
/// one run to the next by more than a bound could hold; it runs where `FLUI_TIME_RELOADS` is `1`
/// and `FLUI_CLI_LIVE_DEVICE` is `desktop`, and skips elsewhere.
#[test]
fn an_image_reload_is_timed_against_the_static_build() {
    const TEST: &str = "an_image_reload_is_timed_against_the_static_build";
    if !on_the_desktop(TEST) {
        return;
    }
    if std::env::var_os("FLUI_TIME_RELOADS").is_none_or(|value| value != "1") {
        eprintln!("skipping {TEST}: set FLUI_TIME_RELOADS=1 to time this host's reloads");
        return;
    }
    let workdir = TempDir::new().expect("scaffold workdir");
    let project = counter_project(workdir.path(), "flui_reload_timing");
    let mut label = "You have pushed the button this many times:".to_owned();
    // The builds an application's author gets: the CI job's own build settings (no incremental
    // compilation, line tables only) leave the run, and the development profile's incremental
    // compilation is named, since a removed `CARGO_INCREMENTAL` left it off on the runner.
    let authored = [
        ("CARGO_INCREMENTAL", Some(OsStr::new("1"))),
        no_rustc_wrapper(),
        ("CARGO_PROFILE_DEV_DEBUG", None),
        ("CARGO_PROFILE_TEST_DEBUG", None),
    ];
    let static_env = [
        [("FLUI_RUN_IMAGES", Some(OsStr::new("0")))].as_slice(),
        &authored,
    ]
    .concat();
    let static_ms = timed_edits(&project, &static_env, "process_restart", &mut label);
    let image_ms = timed_edits(&project, &authored, "reassemble", &mut label);
    eprintln!(
        "{TEST}: from the save to the outcome, the static build took {static_ms:?} ms and an \
         image {image_ms:?} ms"
    );
}

/// Starts `flui run` in `project` with `env`, saves two edits of the counter's label, which reads
/// `label` and is left reading the second edit's, checks each is applied at `tier` (an image
/// built by the recorded compile where `tier` is a reassemble), and answers
/// each reload's milliseconds.
fn timed_edits(
    project: &Path,
    env: &[(&str, Option<&OsStr>)],
    tier: &str,
    label: &mut String,
) -> [u64; 2] {
    let lib = project.join("src/lib.rs");
    let (received, _run, started) = launch(project, "desktop", Edits::Reloaded, env);
    let before = started.unwrap_or_else(|message| panic!("{message}"));
    // A save before the watcher reports its paths is a change the run never sees.
    if !before.iter().any(|event| event["event"] == "run.watch") {
        let deadline = Instant::now() + RELOAD;
        loop {
            let event = received
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap_or_else(|_| panic!("flui run watched no sources within {RELOAD:?}"));
            match event["event"].as_str() {
                Some("run.watch") => break,
                Some("run.app.exit" | "error") => panic!("the app ended before the watch: {event}"),
                _ => {}
            }
        }
    }
    let mut times = [0; 2];
    for (time, edited) in times.iter_mut().zip([
        format!("Pushed so far ({tier}):"),
        format!("Pressed so far ({tier}):"),
    ]) {
        let source = std::fs::read_to_string(&lib).expect("read the counter's library");
        assert!(
            source.contains(label.as_str()),
            "the library shows {label:?}"
        );
        std::fs::write(&lib, source.replacen(label.as_str(), &edited, 1)).expect("save the edit");
        let (before, reload) = next_reload_after(&received, &edited);
        // The static build builds no image; an image of an edit of the sources is the recorded
        // compile's, which is what these times measure (ADR-0394 §1).
        let images = before
            .iter()
            .filter(|event| event["event"] == "run.image")
            .map(|event| event["cargo"].clone())
            .collect::<Vec<Value>>();
        let replayed = if tier == "reassemble" {
            vec![json!(false)]
        } else {
            Vec::new()
        };
        assert_eq!(images, replayed, "the images the edit built: {before:?}");
        assert_eq!(
            reload["outcome"],
            json!({ "applied": { "tier": tier } }),
            "the edit is applied at {tier}: {reload}"
        );
        *time = reload["elapsed_ms"]
            .as_u64()
            .unwrap_or_else(|| panic!("the report has its time: {reload}"));
        *label = edited;
    }
    times
}

/// Whether `FLUI_CLI_LIVE_DEVICE` asks for the desktop scenarios; `test`
/// says it skips otherwise.
fn on_the_desktop(test: &str) -> bool {
    let desktop = std::env::var("FLUI_CLI_LIVE_DEVICE").as_deref() == Ok("desktop");
    if !desktop {
        eprintln!("skipping {test}: set FLUI_CLI_LIVE_DEVICE=desktop to run it on this machine");
    }
    desktop
}

/// The target directory the acceptance application builds into: one under
/// this test binary's own (`CARGO_TARGET_TMPDIR`), kept between runs, so
/// a run after [`the_acceptance_app_builds_and_answers_on_the_desktop`]
/// compiles only the generated crate and not the framework under it.
fn acceptance_target_dir() -> PathBuf {
    Path::new(env!("CARGO_TARGET_TMPDIR")).join("live-agent/acceptance-app")
}

/// Held for one acceptance run: the runs share
/// [`acceptance_target_dir`], and with it the agent's session file `flui run`
/// writes there, so under `cargo test`'s threads one run's client would read
/// the other's credentials. nextest's `live-acceptance-app` group keeps its
/// processes apart; this keeps the threads of one process apart.
static ACCEPTANCE_TARGET: flui_foundation::sync::CrossThreadMutex<()> =
    flui_foundation::sync::CrossThreadMutex::new(());

/// The acceptance application started with `flui run --agent` on the
/// desktop and drawn: its home page has a Settings button. The fields drop
/// in order: the agent's client, then the run, then the receiver of the
/// run's output (the run's last events still reach it while the run stops),
/// the documents the run wrote, its work directory, and last the shared
/// target directory.
struct AcceptanceRun {
    mcp: Mcp,
    /// The generated project, where `flui perf record` finds the run's session.
    project: PathBuf,
    /// The target directory the app builds into, which holds the session file.
    target_dir: PathBuf,
    _run: Session,
    /// Kept open: the thread that forwards `flui run`'s output stops reading
    /// it once nobody receives, and the run's next write to it then fails.
    _received: mpsc::Receiver<Value>,
    _documents: RunDocuments,
    workdir: TempDir,
    _target: flui_foundation::sync::CrossThreadMutexGuard<'static, ()>,
}

impl AcceptanceRun {
    /// Starts the application as package `name`. Each test names its own,
    /// so its build never writes over an executable the previous test ran
    /// in the shared target directory, which Windows can still hold open
    /// for a moment after the run's tree is killed.
    fn start(name: &str) -> Self {
        // A run that panicked releases the lock; the directory is the next
        // run's to use.
        let target = ACCEPTANCE_TARGET.lock();
        let workdir = TempDir::new().expect("scaffold workdir");
        // A storage directory of the run's own: the user's acceptance
        // application keeps its session, and a page it left open cannot start
        // this run on it. Linux takes it under the work directory; the other
        // desktops resolve it in the user's data roots, which the guard empties.
        let storage = format!(
            "dev.flui.acceptance-app.live-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("BUG: the clock is past the epoch")
                .as_nanos()
        );
        let documents = RunDocuments::of(&storage);
        let project = acceptance_project(workdir.path(), name, &storage);
        let data = workdir.path().join("data");
        let target_dir = acceptance_target_dir();
        let (received, run, started) = launch(
            &project,
            "desktop",
            Edits::Ignored,
            &[
                ("XDG_DATA_HOME", Some(data.as_os_str())),
                ("CARGO_TARGET_DIR", Some(target_dir.as_os_str())),
            ],
        );
        started.unwrap_or_else(|message| panic!("{message}"));
        let mut mcp = connect(&project, Some(&target_dir), &received);
        // The app may still be building its first frame: the first read retries.
        mcp.read_until(&received, "home page with a Settings button", |tree| {
            button(tree, "Settings")
        });
        Self {
            mcp,
            project,
            target_dir,
            _run: run,
            _received: received,
            _documents: documents,
            workdir,
            _target: target,
        }
    }

    /// Runs `steps` inside a `flui perf record` span named `scenario`, which appends its
    /// record to `records`. The span starts before the steps (the command says so on stderr)
    /// and stops when its input is closed after them. The record names the run, platform and
    /// commit a workflow gives: `GITHUB_RUN_NUMBER`, `FLUI_FRAME_TIMES_PLATFORM`, `GITHUB_SHA`.
    fn measure(&mut self, records: &Path, scenario: &str, steps: impl FnOnce(&mut Mcp)) {
        let run = std::env::var("GITHUB_RUN_NUMBER").unwrap_or_else(|_| "0".to_owned());
        let platform = std::env::var("FLUI_FRAME_TIMES_PLATFORM")
            .unwrap_or_else(|_| std::env::consts::OS.to_owned());
        let commit = std::env::var("GITHUB_SHA").unwrap_or_default();
        let mut child = flui()
            .current_dir(&self.project)
            .env_remove("FLUI_AGENT_ENDPOINT")
            .env_remove("FLUI_AGENT_TOKEN")
            .env("CARGO_TARGET_DIR", &self.target_dir)
            .args(["perf", "record", "--scenario", scenario, "--run", &run])
            .args(["--platform", &platform, "--commit", &commit])
            .arg(records)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .expect("start flui perf record");
        let mut said = Vec::new();
        let stderr = child.stderr.take().expect("BUG: stderr is piped");
        let record = Recorder(Some(child));
        let mut lines = BufReader::new(stderr).lines();
        loop {
            match lines.next() {
                Some(Ok(line)) if line.contains("Measuring") => break,
                Some(Ok(line)) => said.push(line),
                _ => panic!(
                    "flui perf record ended before its span started:\n{}",
                    said.join("\n")
                ),
            }
        }
        // Read the rest as it comes, so the command never blocks on a full pipe.
        let rest = std::thread::spawn(move || {
            lines
                .map_while(Result::ok)
                .collect::<Vec<String>>()
                .join("\n")
        });
        steps(&mut self.mcp);
        let status = record.finish();
        let rest = rest.join().expect("BUG: the reader does not panic");
        assert!(status.success(), "flui perf record failed: {rest}");
    }
}

/// The acceptance application builds and draws its home page on the
/// desktop. This is the desktop scenario's cold build: nextest runs it
/// first in the `live-acceptance-app` group, with a build's budget
/// (`.config/nextest.toml`), and
/// [`an_agent_drives_the_acceptance_app_on_the_desktop`] after it reuses its
/// target directory, so the scenario's own budget is spent on driving the
/// app and not on compiling the framework. Select this test with the
/// scenario (nextest runs it first): the scenario selected alone builds cold.
#[test]
fn the_acceptance_app_builds_and_answers_on_the_desktop() {
    if !on_the_desktop("the_acceptance_app_builds_and_answers_on_the_desktop") {
        return;
    }
    AcceptanceRun::start("flui_acceptance_build");
}

/// The acceptance application on the desktop, driven through `flui mcp` as
/// an agent drives it: read the tree until the app has drawn it, locate and
/// press Settings, wait for the Settings page (a Back button, no Settings
/// button), press Back, wait for the home page again and for the window to
/// settle; the animation clock answers in between. Only on the desktop: the
/// counter scenario covers the other devices.
#[test]
fn an_agent_drives_the_acceptance_app_on_the_desktop() {
    if !on_the_desktop("an_agent_drives_the_acceptance_app_on_the_desktop") {
        return;
    }
    let mut app = AcceptanceRun::start("flui_acceptance_drive");
    let mcp = &mut app.mcp;
    mcp.call("flui_motion", json!({}))
        .unwrap_or_else(|error| panic!("reading the animation clock failed: {error}"));
    let settings = mcp.locate_button("Settings");
    mcp.call(
        "flui_act",
        json!({ "element": settings, "action": "invoke" }),
    )
    .unwrap_or_else(|error| panic!("pressing Settings failed: {error}"));
    // From here on the agent waits for the app instead of reading in a loop.
    mcp.wait_for(
        "the Settings page",
        json!({ "all": [
            { "appears": button_named("Back") },
            { "gone": button_named("Settings") },
        ] }),
    );
    let back = mcp.locate_button("Back");
    mcp.call("flui_act", json!({ "element": back, "action": "invoke" }))
        .unwrap_or_else(|error| panic!("pressing Back failed: {error}"));
    mcp.wait_for(
        "the home page again",
        json!({ "all": [
            { "appears": button_named("Settings") },
            { "gone": button_named("Back") },
        ] }),
    );
    mcp.wait_for("the window to settle", json!("settled"));
}

/// The acceptance application's frame times on the desktop (ADR-0396 §4): each scenario's steps
/// run inside a `flui perf record` span, an observer beside the driver, and the span's report
/// is appended to the records file `FLUI_FRAME_TIMES` names, which the nightly workflow judges
/// with `flui perf trend`. A scenario keeps the name of its perf baseline file (`tests/perf.rs`),
/// so one name holds both its counts and its frame times. A span sees the page's transition, so
/// each record has frames.
#[test]
fn the_acceptance_app_records_its_frame_times() {
    if !on_the_desktop("the_acceptance_app_records_its_frame_times") {
        return;
    }
    let mut app = AcceptanceRun::start("flui_acceptance_frames");
    // The recorder runs in the project's directory, so a relative path is resolved here first.
    let records = std::env::var_os("FLUI_FRAME_TIMES").map_or_else(
        || app.workdir.path().join("frame-times.jsonl"),
        |path| {
            std::path::absolute(PathBuf::from(path))
                .expect("BUG: the test's working directory resolves a records path")
        },
    );
    let before = std::fs::read_to_string(&records).map_or(0, |text| text.lines().count());

    let settings = app.mcp.locate_button("Settings");
    app.measure(&records, "app_settings_open", |mcp| {
        mcp.call(
            "flui_act",
            json!({ "element": settings, "action": "invoke" }),
        )
        .unwrap_or_else(|error| panic!("pressing Settings failed: {error}"));
        mcp.wait_for(
            "the Settings page",
            json!({ "all": [
                { "appears": button_named("Back") },
                { "gone": button_named("Settings") },
            ] }),
        );
        mcp.wait_for("the window to settle", json!("settled"));
    });
    let back = app.mcp.locate_button("Back");
    app.measure(&records, "app_settings_close", |mcp| {
        mcp.call("flui_act", json!({ "element": back, "action": "invoke" }))
            .unwrap_or_else(|error| panic!("pressing Back failed: {error}"));
        mcp.wait_for(
            "the home page again",
            json!({ "all": [
                { "appears": button_named("Settings") },
                { "gone": button_named("Back") },
            ] }),
        );
        mcp.wait_for("the window to settle", json!("settled"));
    });

    let text = std::fs::read_to_string(&records).expect("the records file");
    let recorded: Vec<Value> = text
        .lines()
        .skip(before)
        .map(|line| serde_json::from_str(line).expect("a record is JSON"))
        .collect();
    let scenarios: Vec<&str> = recorded
        .iter()
        .map(|record| {
            record["scenario"]
                .as_str()
                .expect("a record names its scenario")
        })
        .collect();
    assert_eq!(
        scenarios,
        ["app_settings_open", "app_settings_close"],
        "{text}"
    );
    for record in &recorded {
        assert!(
            record["report"]["frames"]
                .as_u64()
                .is_some_and(|frames| frames > 0),
            "the span saw the transition's frames: {record}"
        );
    }
}
/// A locator of the button a user sees as `name`.
fn button_named(name: &str) -> Value {
    json!({ "role": "button", "name": { "match": "exact", "text": name } })
}

impl Mcp {
    /// The element reference of the one button named `name`, found with
    /// `flui_locate`.
    fn locate_button(&mut self, name: &str) -> String {
        let text = self
            .call(
                "flui_locate",
                json!({ "locator": button_named(name), "max_matches": 2 }),
            )
            .unwrap_or_else(|error| panic!("locating the {name} button failed: {error}"));
        let found: Value = serde_json::from_str(&text).expect("the matches are JSON");
        let matches = found["matches"]
            .as_array()
            .expect("the reply lists matches");
        assert_eq!(matches.len(), 1, "one {name} button: {text}");
        matches[0]["element"]
            .as_str()
            .unwrap_or_else(|| panic!("the match names its element: {text}"))
            .to_owned()
    }

    /// Holds out with `flui_wait` until `condition` holds, for at most
    /// [`SETTLE`]; an unsatisfied wait fails with what the app last saw.
    fn wait_for(&mut self, what: &str, condition: Value) {
        let timeout_ms = u64::try_from(SETTLE.as_millis()).expect("BUG: SETTLE fits in u64 ms");
        let text = self
            .call(
                "flui_wait",
                json!({ "condition": condition, "timeout_ms": timeout_ms }),
            )
            .unwrap_or_else(|error| panic!("waiting for {what} failed: {error}"));
        let outcome: Value = serde_json::from_str(&text).expect("the outcome is JSON");
        assert_eq!(
            outcome["end"], "satisfied",
            "no {what} within {SETTLE:?}: {text}"
        );
    }
}

/// The directories a desktop outside Linux keeps the scenario's documents
/// in (`flui_native::storage::data_dirs`), removed when the scenario ends.
struct RunDocuments {
    dirs: Vec<PathBuf>,
}

impl RunDocuments {
    fn of(storage: &str) -> Self {
        let roots: &[&str] = if cfg!(windows) {
            &["APPDATA", "LOCALAPPDATA"]
        } else if cfg!(target_os = "macos") {
            &["HOME"]
        } else {
            &[]
        };
        let dirs = roots
            .iter()
            .filter_map(std::env::var_os)
            .map(|root| {
                let root = PathBuf::from(root);
                if cfg!(target_os = "macos") {
                    root.join("Library/Application Support").join(storage)
                } else {
                    root.join(storage)
                }
            })
            .collect::<Vec<PathBuf>>();
        Self { dirs }
    }
}

impl Drop for RunDocuments {
    fn drop(&mut self) {
        for dir in &self.dirs {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

/// The report a failed Simulator run prints is read from commands and files this host has too.
#[cfg(unix)]
#[test]
fn a_failure_report_keeps_the_end_of_a_command_and_the_newest_crash_reports() {
    let sh = |script: &str, within: Duration| {
        output_within(Command::new("sh").args(["-c", script]), within)
    };
    assert_eq!(
        sh("echo out; echo err >&2", Duration::from_secs(30)),
        "out\nerr\n"
    );
    assert_eq!(
        sh("echo first; exec sleep 60", Duration::from_millis(500)),
        "first\n\n(still running at its deadline, killed)"
    );
    let long = sh(
        "head -c 40000 /dev/zero | tr '\\0' a; echo end",
        Duration::from_secs(30),
    );
    assert_eq!(u64::try_from(long.len()), Ok(REPORT_BYTES));
    assert!(long.starts_with('a') && long.ends_with("aend\n"), "{long}");
    let missing = output_within(
        &mut Command::new("/nonexistent/flui-no-such-tool"),
        Duration::from_secs(1),
    );
    assert!(missing.starts_with("(not run: "), "{missing}");

    let reports = TempDir::new().expect("a directory of reports");
    let before = SystemTime::now() - Duration::from_secs(3600);
    assert_eq!(
        crash_reports(&reports.path().join("absent"), before),
        format!("(no {})", reports.path().join("absent").display())
    );
    assert_eq!(
        crash_reports(reports.path(), before),
        format!("(none in {})", reports.path().display())
    );
    let old = std::fs::File::create(reports.path().join("old.ips")).expect("an old report");
    old.set_modified(before - Duration::from_secs(60))
        .expect("date the old report");
    for (name, age) in [("a.ips", 40), ("b.ips", 30), ("c.ips", 20), ("d.ips", 10)] {
        let path = reports.path().join(name);
        std::fs::write(&path, format!("report {name}")).expect("write a report");
        std::fs::File::options()
            .write(true)
            .open(&path)
            .and_then(|report| report.set_modified(SystemTime::now() - Duration::from_secs(age)))
            .expect("date a report");
    }
    std::fs::write(
        reports.path().join("d.ips"),
        "x".repeat(usize::try_from(REPORT_BYTES).expect("fits") + 100),
    )
    .expect("a report longer than what is kept");
    let read = crash_reports(reports.path(), before);
    let named = |name: &str| read.contains(&reports.path().join(name).display().to_string());
    assert!(
        named("d.ips") && named("c.ips") && named("b.ips") && !named("a.ips") && !named("old.ips"),
        "the newest {CRASH_REPORTS} since the run began: {read}"
    );
    assert!(
        read.contains("report c.ips") && read.contains("report b.ips"),
        "{read}"
    );
    assert_eq!(
        u64::try_from(read.matches('x').count()),
        Ok(REPORT_BYTES),
        "a long report is cut to its beginning"
    );
}
