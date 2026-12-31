//! `flui run --agent` and `flui mcp`, end to end on a fixture app.
//!
//! The fixture stands in for a FLUI app's driver agent (ADR-0239): it binds
//! the endpoint it is given, checks the launch token and answers the
//! protocol's hello and three of its methods. The real server's
//! behaviour is pinned by `flui-app`'s agent tests; what is pinned here is
//! the CLI's half: the feature and environment it launches the app with, the
//! session file it writes, and the MCP calls that reach the endpoint.
use std::io::{BufRead as _, BufReader, Lines, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use assert_cmd::cargo::cargo_bin_cmd;
use flui_protocol::version::PROTOCOL_VERSION;
use serde_json::{Value, json};
use tempfile::TempDir;

/// The fixture app. It prints whether its facade was built with the
/// `driver` feature, and with `FIXTURE_EXIT` set exits right after; with
/// `FIXTURE_ABORT` set it panics, catches the panic and aborts.
const FIXTURE_MAIN: &str = r##"
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};

fn field(line: &str, key: &str) -> Option<String> {
    let at = line.find(key)? + key.len();
    let rest = &line[at..];
    let rest = rest.trim_start_matches('"');
    Some(rest.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '.').collect())
}

fn main() {
    println!("FIXTURE_DRIVER {}", flui::DRIVER);
    // `cargo run` names the package it runs to the process; the run that starts the built
    // executable names none.
    println!("FIXTURE_PACKAGE {}", std::env::var("CARGO_PKG_NAME").unwrap_or_default());
    println!("FIXTURE_LIBRARY_PATH {}", std::env::var("LD_LIBRARY_PATH").unwrap_or_default());
    if std::env::var_os("FIXTURE_EXIT").is_some() {
        return;
    }
    if std::env::var_os("FIXTURE_ABORT").is_some() {
        // The default hook writes the panic's text and location to standard error.
        let _ = std::panic::catch_unwind(|| panic!("fixture panicked on purpose"));
        // A child that outlives the app holds its standard error open past the exit, so the
        // run reads the line left under way at the grace's end, not at the stream's.
        let _ = std::process::Command::new("sleep")
            .arg("5")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .spawn();
        if std::env::var_os("FIXTURE_CUT_LINE").is_some() {
            // A line as long as the run's line bound, less one byte, then the `\r` that may
            // open its ending: the run hands it on as a piece and keeps the `\r` back.
            eprint!("{}\r", "x".repeat(65535));
        } else {
            eprint!("fixture left this line open");
        }
        std::process::abort();
    }
    let endpoint = std::env::var("FLUI_AGENT_ENDPOINT").expect("endpoint");
    let token = std::env::var("FLUI_AGENT_TOKEN").expect("token");
    let listener = UnixListener::bind(&endpoint).expect("bind");
    // A client reads over one connection and acts over another.
    for stream in listener.incoming() {
        let (stream, token) = (stream.expect("accept"), token.clone());
        std::thread::spawn(move || serve(stream, &token));
    }
}

fn serve(stream: UnixStream, token: &str) {
    let mut writer = stream.try_clone().expect("clone");
    let mut lines = BufReader::new(stream).lines();
    let Some(Ok(hello)) = lines.next() else { return };
    if !hello.contains(token) || !hello.contains(r#""protocol":"__PROTOCOL__""#) {
        return; // the real server closes unread on a wrong token
    }
    let pid = std::process::id();
    writeln!(writer, r#"{{"hello":{{"protocol":"__PROTOCOL__","epoch":"0000001","app":{{"name":"app","pid":{pid},"target":"desktop"}},"capabilities":{{"paths":[],"pointers":[],"captures":[],"methods":["window.list","window.snapshot","element.perform_action","clock.set"]}}}}}}"#).unwrap();
    for line in lines {
        let Ok(line) = line else { return };
        let id = field(&line, r#""id":"#).expect("id");
        let method = field(&line, r#""method":"#).expect("method");
        let reply = match method.as_str() {
            "window.list" => {
                // An event and a late answer to some earlier request come first: the
                // client takes the line that answers its own id.
                writeln!(writer, r#"{{"event": "events.gap","params":{{"missed":1}}}}"#).unwrap();
                writeln!(writer, r#"{{"id":999,"result":{{"windows":[]}}}}"#).unwrap();
                format!(r#"{{"id":{id},"result":{{"windows":["w1"]}}}}"#)
            }
            "window.snapshot" => format!(
                r#"{{"id":{id},"result":{{"truncated":false,"nodes":[{{"depth":0,"id":"e1","role":"button","native_role":"button"}}]}}}}"#
            ),
            "element.perform_action" => {
                writeln!(writer, r#"{{"id":{id},"result":{{"via":"semantic"}}}}"#).unwrap();
                println!("FIXTURE_ACTED {line}");
                std::process::exit(0);
            }
            _ => format!(r#"{{"id":{id},"error":{{"code":"invalid_argument","message":"the fixture does not do that","retry":"never"}}}}"#),
        };
        writeln!(writer, "{reply}").unwrap();
    }
}
"##;

/// A fixture app depending on `dependency`, a stand-in facade with a
/// `driver` feature.
fn fixture(root: &Path, dependency: &str) -> std::path::PathBuf {
    fixture_as(root, dependency, dependency)
}

/// A fixture app naming `dependency` under the key `key` (`package =` when
/// they differ), as an app that renames the facade does.
fn fixture_as(root: &Path, dependency: &str, key: &str) -> std::path::PathBuf {
    let facade = root.join("facade");
    std::fs::create_dir_all(facade.join("src")).expect("fixture");
    std::fs::write(
        facade.join("Cargo.toml"),
        format!(
            "[package]\nname = \"{dependency}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\
             [lib]\nname = \"flui\"\n[features]\ndriver = []\n"
        ),
    )
    .expect("fixture");
    std::fs::write(
        facade.join("src/lib.rs"),
        "pub const DRIVER: bool = cfg!(feature = \"driver\");\n",
    )
    .expect("fixture");
    let app = root.join("app");
    std::fs::create_dir_all(app.join("src")).expect("fixture");
    // A renamed dependency is reached by its key, not its library name.
    let (declaration, krate) = if key == dependency {
        (
            format!("{key} = {{ path = \"../facade\" }}"),
            "flui".to_owned(),
        )
    } else {
        (
            format!("{key} = {{ package = \"{dependency}\", path = \"../facade\" }}"),
            key.replace('-', "_"),
        )
    };
    std::fs::write(
        app.join("Cargo.toml"),
        format!(
            "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\
             [workspace]\n[dependencies]\n{declaration}\n"
        ),
    )
    .expect("fixture");
    std::fs::write(
        app.join("src/main.rs"),
        FIXTURE_MAIN
            .replace("__PROTOCOL__", &PROTOCOL_VERSION.to_string())
            .replace("flui::DRIVER", &format!("{krate}::DRIVER")),
    )
    .expect("fixture");
    app
}

fn flui() -> Command {
    Command::new(env!("CARGO_BIN_EXE_flui"))
}

/// `flui mcp` in a project, one call and its result at a time.
pub(crate) struct Mcp {
    child: Child,
    /// Closed to end the server.
    stdin: Option<ChildStdin>,
    replies: Lines<BufReader<ChildStdout>>,
    next_id: u64,
    /// Where the server runs, and the target directory it was given: [`Mcp::tree`] reads the app
    /// of the same session.
    place: (PathBuf, Option<PathBuf>),
}

impl Mcp {
    /// `flui mcp` with `args` in `project`, finding the session file in `target_dir` when the
    /// app builds into one of its own.
    pub(crate) fn start(project: &Path, target_dir: Option<&Path>, args: &[&str]) -> Self {
        let mut command = flui();
        command
            .current_dir(project)
            .env("NO_COLOR", "1")
            // A continuous integration run asks for it, and a tool answers in plain text all the same.
            .env("CARGO_TERM_COLOR", "always")
            .env_remove("FLUI_AGENT_ENDPOINT")
            .env_remove("FLUI_AGENT_TOKEN");
        if let Some(dir) = target_dir {
            command.env("CARGO_TARGET_DIR", dir);
        }
        let mut child = command
            .arg("mcp")
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("start flui mcp");
        let replies = BufReader::new(child.stdout.take().expect("BUG: stdout is piped")).lines();
        Self {
            stdin: child.stdin.take(),
            child,
            replies,
            next_id: 1,
            place: (project.to_owned(), target_dir.map(Path::to_owned)),
        }
    }

    /// The result of the JSON-RPC request `method`.
    pub(crate) fn request(&mut self, method: &str, params: Value) -> Value {
        let request =
            json!({ "jsonrpc": "2.0", "id": self.next_id, "method": method, "params": params });
        self.next_id += 1;
        let stdin = self.stdin.as_mut().expect("BUG: open until `finish`");
        writeln!(stdin, "{request}").expect("write to flui mcp");
        let line = self.replies.next().expect("flui mcp replied");
        let mut reply: Value = serde_json::from_str(&line.expect("read from flui mcp"))
            .expect("flui mcp replies in JSON");
        assert_eq!(reply["id"], request["id"], "{reply}");
        assert!(reply.get("error").is_none(), "{reply}");
        reply["result"].take()
    }

    /// What the tool answered, or the error object of its refusal. An answer that holds elements
    /// is the lines a model reads.
    pub(crate) fn call(&mut self, tool: &str, arguments: Value) -> Result<Value, Value> {
        let mut result = self.request(
            "tools/call",
            json!({ "name": tool, "arguments": arguments }),
        );
        if result["isError"] != false {
            return Err(result["structuredContent"].take());
        }
        Ok(match result.get_mut("structuredContent") {
            Some(answer) => answer.take(),
            None => result["content"][0]["text"].take(),
        })
    }

    /// The window's tree with what the lines leave out, the elements' bounds among it, or the
    /// event of its refusal: `flui drive --json` beside the server, in the same session.
    pub(crate) fn tree(&self) -> Result<Value, Value> {
        let (project, target_dir) = &self.place;
        let mut command = flui();
        command
            .current_dir(project)
            .env_remove("FLUI_AGENT_ENDPOINT")
            .env_remove("FLUI_AGENT_TOKEN");
        if let Some(dir) = target_dir {
            command.env("CARGO_TARGET_DIR", dir);
        }
        let output = command
            .args(["--json", "drive", "window", "snapshot"])
            .output()
            .expect("run flui drive");
        let said = String::from_utf8_lossy(&output.stdout);
        let first = said
            .lines()
            .next()
            .expect("flui drive says what came of it");
        let mut event: Value = serde_json::from_str(first).expect("an event in JSON");
        if output.status.success() {
            Ok(event["result"].take())
        } else {
            Err(event)
        }
    }

    /// Closes the server's input, which ends it.
    fn finish(mut self) {
        drop(self.stdin.take());
        let status = self.child.wait().expect("flui mcp ends");
        assert!(status.success(), "{status}");
    }
}

impl Drop for Mcp {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn an_optimized_agent_build_is_refused_where_no_crate_keeps_the_agent() {
    let tmp = TempDir::new().unwrap();
    let app = fixture(tmp.path(), "flui-widgets");

    let optimized = cargo_bin_cmd!("flui")
        .current_dir(&app)
        .args(["run", "--agent", "--release", "--no-hot-reload"])
        .assert()
        .failure();
    let stderr = String::from_utf8_lossy(&optimized.get_output().stderr).into_owned();
    assert!(stderr.contains("names neither"), "{stderr}");
}

/// The lines the app printed, from `flui run --json`'s events.
#[cfg(unix)]
fn app_lines(events: impl std::io::BufRead) -> Vec<String> {
    events
        .lines()
        .filter_map(|line| {
            let event: Value = serde_json::from_str(&line.expect("an event line")).ok()?;
            (event["event"] == "run.app.log")
                .then(|| event["line"].as_str().expect("a log line").to_owned())
        })
        .collect()
}

#[cfg(unix)]
#[test]
fn an_optimized_agent_build_turns_on_the_driver_feature_and_a_debug_one_needs_none() {
    for (args, key, driver) in [
        (&["--release"][..], "flui", true),
        // The feature goes through the key an app renamed the facade to.
        (&["--release"][..], "ui", true),
        (&["--profile", "release"][..], "flui", true),
        (&[][..], "flui", false),
    ] {
        let tmp = TempDir::new().unwrap();
        let app = fixture_as(tmp.path(), "flui", key);
        let mut run = flui()
            .current_dir(&app)
            .env("CARGO_TARGET_DIR", tmp.path().join("target"))
            .env("CARGO_NET_OFFLINE", "true")
            .env("FIXTURE_EXIT", "1")
            .args(["--json", "run", "--agent", "--no-hot-reload"])
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let lines = app_lines(BufReader::new(run.stdout.take().unwrap()));
        run.wait().unwrap();
        assert!(
            lines.contains(&format!("FIXTURE_DRIVER {driver}")),
            "{args:?} as `{key}`: {lines:?}"
        );
    }
}

/// A `flui run --agent` of a test, which ends as a supervisor ends it, a failed test's too: a run that is
/// killed cannot stop the app it started.
#[cfg(unix)]
struct Run(Child);

#[cfg(unix)]
impl Run {
    /// Asks the run to end, and waits until it did.
    fn end(mut self) {
        let is_ended = self.stop();
        assert!(is_ended, "`SIGTERM` ends the run");
    }

    /// Whether the run ended within the time it has to stop its app.
    fn stop(&mut self) -> bool {
        use rustix::process::{Pid, Signal, kill_process};
        use std::time::{Duration, Instant};

        if matches!(self.0.try_wait(), Ok(None)) {
            let _ = kill_process(Pid::from_child(&self.0), Signal::TERM);
        }
        let deadline = Instant::now() + Duration::from_secs(20);
        while matches!(self.0.try_wait(), Ok(None)) {
            if Instant::now() > deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        true
    }
}

#[cfg(unix)]
impl Drop for Run {
    fn drop(&mut self) {
        if !self.stop() {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

/// `app_reload` reaches the `flui run --agent` that started the app, at the run endpoint its
/// session file names (ADR-0401): a reload of the build the app runs leaves it running, a save
/// restarts it once on the executable its build wrote, and a reload of a broken build
/// answers the compiler's errors. The answer is the report the run writes as
/// its `run.reload` event.
#[cfg(unix)]
#[test]
fn an_agent_reloads_the_app_through_the_run_that_started_it() {
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    let tmp = TempDir::new().unwrap();
    let app = fixture(tmp.path(), "flui");
    let target = tmp.path().join("target");
    let mut run = Run(flui()
        .current_dir(&app)
        .env("CARGO_TARGET_DIR", &target)
        .env("CARGO_NET_OFFLINE", "true")
        .env_remove("CARGO_PKG_NAME")
        .args(["--json", "run", "--agent", "--no-build-overlay"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap());
    let stdout = run.0.stdout.take().unwrap();
    let (sender, events) = mpsc::channel::<Value>();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if let Ok(event) = serde_json::from_str::<Value>(&line)
                && sender.send(event).is_err()
            {
                break;
            }
        }
    });
    let next = |name: &str| -> Value {
        let deadline = Instant::now() + Duration::from_secs(300);
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let event = events
                .recv_timeout(left)
                .unwrap_or_else(|_| panic!("no `{name}` in time"));
            if event["event"] == name {
                return event;
            }
        }
    };
    let ready = next("run.agent.ready");
    next("run.watch");
    let session = std::path::PathBuf::from(ready["session"].as_str().unwrap());
    let listed: Value = serde_json::from_str(&std::fs::read_to_string(&session).unwrap()).unwrap();
    assert!(
        listed["run"].is_string(),
        "the session file names the run endpoint: {listed}"
    );
    assert_eq!(
        ready["run"], listed["run"],
        "`run.agent.ready` reports the run endpoint the file names"
    );

    let mut mcp = Mcp::start(&app, Some(&target), &["--caps", "control"]);
    let reloaded = |mcp: &mut Mcp| {
        mcp.call("app_reload", json!({}))
            .unwrap_or_else(|error| panic!("{error}"))
    };

    // The events up to the next `run.reload`, that report among them.
    let until_reload = || -> (Value, Vec<Value>) {
        let deadline = Instant::now() + Duration::from_secs(300);
        let mut seen = Vec::new();
        loop {
            let event = events
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .expect("a `run.reload` in time");
            if event["event"] == "run.reload" {
                return (event, seen);
            }
            seen.push(event);
        }
    };
    let stopped = |seen: &[Value]| seen.iter().any(|e| e["event"] == "run.app.stop");
    let unchanged = json!("unchanged");
    let restarted = json!({ "applied": { "tier": "process_restart" } });

    // Both of the server's connections open before the restart, so the calls after it have a
    // dead one each to replace.
    let windows = mcp.call("window_list", json!({}));
    assert_eq!(windows, Ok(json!({ "windows": ["w1@0001"] })));
    let clock_set = |mcp: &mut Mcp| {
        mcp.call("clock_set", json!({}))
            .expect_err("the fixture has no clock")["code"]
            .clone()
    };
    assert_eq!(clock_set(&mut mcp), "invalid_argument");
    // The run idles before it is asked: a report counts from the call, not from the last event.
    std::thread::sleep(Duration::from_millis(1500));
    let asked = Instant::now();
    let report = reloaded(&mut mcp);
    let took = u64::try_from(asked.elapsed().as_millis()).unwrap();
    assert!(
        report["elapsed_ms"].as_u64().is_some_and(|ms| ms <= took),
        "the reload took at most the {took} ms of its call: {report}"
    );
    // Nothing was edited since the app started: the build is the one it runs.
    assert_eq!(report["outcome"], unchanged, "{report}");
    let (reported, seen) = until_reload();
    assert_eq!(reported["outcome"], report["outcome"], "{reported}");
    assert_eq!(reported["elapsed_ms"], report["elapsed_ms"], "{reported}");
    // A reload a client asked for, and no edit placed higher, is reported as asked for, with
    // the reason the terminal prints (ADR-0393 §5).
    assert_eq!(report["reason"], json!({ "kind": "requested" }), "{report}");
    assert_eq!(reported["reason"], report["reason"], "{reported}");
    assert!(!stopped(&seen), "an unchanged build leaves the app running");

    // A save rebuilds and restarts the app, which runs the executable the build wrote, started
    // by the run itself rather than by a `cargo run` that would build again.
    let source = app.join("src/main.rs");
    let mut edited = std::fs::read_to_string(&source).unwrap();
    // A change of the code: an edit of a comment alone builds the same executable, which the
    // app already runs.
    edited.push_str("\n#[used]\nstatic EDITED: [u8; 6] = *b\"edited\";\n");
    std::fs::write(&source, edited).unwrap();
    let (saved, saved_seen) = until_reload();
    assert_eq!(saved["outcome"], restarted, "{saved}");
    assert_eq!(
        saved["reason"],
        json!({ "kind": "edited", "file": "src/main.rs" }),
        "a save is reported by the file it changed, relative to the run: {saved}"
    );
    assert!(stopped(&saved_seen), "the save's build replaced the app");
    // The restarted app's lines may come before the reload's report: the ones the report's
    // events hold are read first.
    let deadline = Instant::now() + Duration::from_secs(120);
    let mut package = None;
    let mut earlier = saved_seen.iter().cloned();
    let library_path = loop {
        let event = earlier.next().unwrap_or_else(|| {
            events
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .expect("the restarted app")
        });
        let line = event["line"].as_str().unwrap_or_default();
        if let Some(name) = line.strip_prefix("FIXTURE_PACKAGE ") {
            package = Some(name.to_owned());
        } else if let Some(path) = line.strip_prefix("FIXTURE_LIBRARY_PATH ") {
            break path.to_owned();
        }
    };
    assert_eq!(
        package.as_deref(),
        Some(""),
        "the run starts the built executable itself, not `cargo run`"
    );
    if cfg!(target_os = "linux") {
        // The loader searches the build's own libraries, as under `cargo run`.
        let deps = target.join("debug/deps");
        assert!(
            std::env::split_paths(&library_path).any(|dir| dir == deps),
            "{library_path}"
        );
    }
    // The save and a reload of the same edit restart the app once.
    let report = reloaded(&mut mcp);
    assert_eq!(report["outcome"], unchanged, "{report}");
    let (_, seen) = until_reload();
    assert!(!stopped(&seen), "the reload after the save kept the app");

    // A build of the content the app runs leaves it running, though cargo built it again: an
    // edit of a comment alone builds the same executable.
    let mut commented = std::fs::read_to_string(&source).unwrap();
    commented.push_str("\n// a comment\n");
    std::fs::write(&source, commented).unwrap();
    let (commented, seen) = until_reload();
    assert_eq!(commented["outcome"], unchanged, "{commented}");
    assert!(!stopped(&seen), "a build of the same content kept the app");
    // An app that is gone runs no build: the reload starts the build the app ran again.
    let started = saved_seen
        .iter()
        .find(|event| event["event"] == "run.app.start")
        .and_then(|event| event["pid"].as_u64())
        .expect("the replaced app's start");
    assert!(
        Command::new("kill")
            .arg(started.to_string())
            .status()
            .unwrap()
            .success()
    );
    let deadline = Instant::now() + Duration::from_secs(60);
    while events
        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        .expect("the killed app's exit")["event"]
        != "run.app.exit"
    {}
    let report = reloaded(&mut mcp);
    assert_eq!(report["outcome"], restarted, "{report}");
    let (_, seen) = until_reload();
    let started = seen
        .iter()
        .find(|event| event["event"] == "run.app.start")
        .expect("the reload started the app again");
    let started = started["pid"].as_i64().expect("its process");

    // A call that acts, which is never sent twice, reaches the restarted app, not the dead
    // connection to the one the reload stopped: the fixture answers `clock.set` with its own
    // error.
    assert_eq!(clock_set(&mut mcp), "invalid_argument");
    std::fs::write(app.join("src/main.rs"), "fn main() { this is not rust }\n").unwrap();
    let report = mcp
        .call("app_reload", json!({ "at_least": "restart" }))
        .unwrap_or_else(|error| panic!("a failed build is an outcome, not an error: {error}"));
    let errors = &report["outcome"]["failed"]["diagnostics"];
    assert!(
        errors[0]["message"].as_str().is_some_and(|m| !m.is_empty()),
        "the compiler's error comes back: {report}"
    );
    // A restart builds before it stops the app, as `R` does: its failed build leaves the app
    // running, as the rebuild a save starts does (ADR-0393 §2).
    let mut app_stopped = false;
    loop {
        let event = events
            .recv_timeout(Duration::from_secs(60))
            .expect("the restart's report");
        app_stopped |= event["event"] == "run.app.stop";
        if event["event"] == "run.reload" && event["elapsed_ms"] == report["elapsed_ms"] {
            break;
        }
    }
    assert!(
        !app_stopped,
        "a restart whose build failed leaves the app running"
    );

    let refused = mcp.call("app_reload", json!({ "at_least": "hot" }));
    assert_eq!(
        refused.expect_err("an unknown tier is refused")["code"],
        "invalid_argument"
    );

    mcp.finish();
    run.end();
    let pid = rustix::process::Pid::from_raw(i32::try_from(started).unwrap()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while rustix::process::test_kill_process(pid).is_ok() {
        assert!(Instant::now() < deadline, "the app outlived its run");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// An app that aborts leaves its exit and its standard error with the `flui run --agent` that
/// started it: `app_process` answers the signal and the panic's text after the process and its
/// endpoint are gone, and the line left under way while a child of the app holds its standard
/// error open: an open line without `--json`, and with it a line cut at the run's bound just
/// before its `\r`, whose `\r` is no line. The run still forwards that standard error: as
/// `run.app.log` with `--json`, and otherwise written on to its own standard error.
#[cfg(unix)]
#[test]
fn an_aborted_apps_exit_and_panic_are_read_through_the_run() {
    use std::io::Read as _;
    use std::time::{Duration, Instant};

    let tmp = TempDir::new().unwrap();
    let app = fixture(tmp.path(), "flui");
    let target = tmp.path().join("target");
    for json in [true, false] {
        let mut run = flui();
        run.current_dir(&app)
            .env("CARGO_TARGET_DIR", &target)
            .env("CARGO_NET_OFFLINE", "true")
            .env("FIXTURE_ABORT", "1");
        if json {
            run.env("FIXTURE_CUT_LINE", "1");
        }
        if json {
            run.arg("--json");
        }
        let mut run = Run(run
            .args(["run", "--agent", "--no-build-overlay"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap());
        let mut stdout = run.0.stdout.take().unwrap();
        let mut stderr = run.0.stderr.take().unwrap();
        let printed = std::thread::spawn(move || {
            let mut text = String::new();
            let _ = stdout.read_to_string(&mut text);
            text
        });
        let written = std::thread::spawn(move || {
            let mut text = String::new();
            let _ = stderr.read_to_string(&mut text);
            text
        });

        let mut mcp = Mcp::start(&app, Some(&target), &["--caps", "control"]);
        // Asked until the run has started the app and seen it end: before that the session
        // file, the run endpoint or the process is not there yet.
        let deadline = Instant::now() + Duration::from_secs(300);
        let state = loop {
            let state = mcp.call("app_process", json!({}));
            match state {
                Ok(state) if state["running"] == false => break state,
                _ => assert!(
                    Instant::now() < deadline,
                    "the app's end never reached `app_process`: {state:?}"
                ),
            }
            std::thread::sleep(Duration::from_millis(200));
        };
        assert_eq!(state["signal"], 6, "SIGABRT ended the app: {state}");
        assert!(state["code"].is_null(), "{state}");
        let tail = state["stderr"]
            .as_array()
            .unwrap_or_else(|| panic!("the tail of its standard error: {state}"));
        assert!(
            tail.iter().any(|line| line
                .as_str()
                .is_some_and(|line| line.contains("panicked at"))),
            "the panic's location: {state}"
        );
        assert!(
            tail.contains(&json!("fixture panicked on purpose")),
            "the panic's text: {state}"
        );
        if json {
            // The piece is the tail's last line: the `\r` behind it is no line under way.
            let last = tail.last().and_then(Value::as_str).unwrap_or_default();
            assert!(
                !last.is_empty() && last.bytes().all(|byte| byte == b'x'),
                "the cut line's piece is the tail's last: {state}"
            );
        } else {
            assert_eq!(
                tail.last(),
                Some(&json!("fixture left this line open")),
                "a line under way when the grace ends is the tail's last: {state}"
            );
        }

        mcp.finish();
        run.end();
        let (printed, written) = (printed.join().unwrap(), written.join().unwrap());
        if json {
            let forwarded = printed.lines().any(|line| {
                serde_json::from_str::<Value>(line).is_ok_and(|event| {
                    event["event"] == "run.app.log"
                        && event["stream"] == "stderr"
                        && event["line"] == "fixture panicked on purpose"
                })
            });
            assert!(
                forwarded,
                "the run forwards the app's standard error: {printed}"
            );
            assert!(
                !written.contains("fixture panicked on purpose"),
                "with `--json` the app's standard error is only in events: {written}"
            );
        } else {
            assert!(
                written.contains("fixture panicked on purpose\n"),
                "the run writes the app's standard error on: {written}"
            );
        }
    }
}

#[test]
fn mcp_without_a_running_app_says_how_to_start_one() {
    let tmp = TempDir::new().unwrap();
    let target = tmp.path().join("target");
    let mut mcp = Mcp::start(tmp.path(), Some(&target), &["--caps", "control"]);
    // The app's side and the run's say the same.
    for tool in ["window_list", "app_process"] {
        let refused = mcp.call(tool, json!({})).expect_err("there is no app");
        assert_eq!(refused["code"], "gone", "{refused}");
        assert_eq!(refused["kind"], "process", "{refused}");
        assert_eq!(refused["retry"], "when_appears", "{refused}");
        let message = refused["message"].as_str().expect("a message");
        assert!(message.contains("flui run --agent"), "{message}");
    }
    mcp.finish();
}

/// The flags are the server's grant: what the tool list holds is what they gave, and a name
/// they get wrong is refused before the server starts.
#[test]
fn the_flags_of_mcp_say_which_tools_it_lists() {
    let tmp = TempDir::new().unwrap();
    let listed = |args: &[&str]| -> Vec<String> {
        let mut mcp = Mcp::start(tmp.path(), None, args);
        let list = mcp.request("tools/list", json!({}));
        mcp.finish();
        let tools = list["tools"].as_array().expect("a list");
        let name = |tool: &Value| tool["name"].as_str().expect("a name").to_owned();
        tools.iter().map(name).collect()
    };
    let core = listed(&[]);
    assert!(core.contains(&"element_tap".to_owned()), "{core:?}");
    assert!(!core.contains(&"app_reload".to_owned()), "{core:?}");
    let more = listed(&["--caps", "control,perf"]);
    for tool in ["app_reload", "perf_start", "element_tap"] {
        assert!(more.contains(&tool.to_owned()), "{tool}: {more:?}");
    }
    let path = "dialog_answer_path".to_owned();
    assert!(!more.contains(&path), "{more:?}");
    let allowed = listed(&["--caps", "control", "--allow", "files"]);
    assert!(allowed.contains(&path), "{allowed:?}");
    assert_eq!(listed(&["--tools", "window_snapshot"]), ["window_snapshot"]);
    let read_only = listed(&["--read-only"]);
    assert!(
        read_only.contains(&"window_snapshot".to_owned())
            && !read_only.contains(&"element_tap".to_owned()),
        "{read_only:?}"
    );
    let without = listed(&["--exclude-tools", "element_tap"]);
    assert_eq!(without.len(), core.len() - 1, "{without:?}");

    for (args, said) in [
        (&["--tools", "app_reload"][..], "`control` group"),
        (&["--tools", "flui_tap"][..], "no tool is named `flui_tap`"),
        (
            &["--caps", "everything"][..],
            "[possible values: control, input",
        ),
        (&["--allow", "files"][..], "of the `control` group"),
        (
            &["--allow", "os"][..],
            "[possible values: launch, files, references]",
        ),
        (&["--idle-timeout", "0s"][..], "`never`"),
        (&["--keep-text"][..], "--traces <DIR>"),
        (
            &["--traces", "kept", "--idle-timeout", "5m"][..],
            "cannot be used with",
        ),
    ] {
        let refused = cargo_bin_cmd!("flui")
            .arg("mcp")
            .args(args)
            .assert()
            .code(2);
        let stderr = String::from_utf8_lossy(&refused.get_output().stderr).into_owned();
        assert!(stderr.contains(said), "{args:?}: {stderr}");
    }
}

#[cfg(unix)]
#[test]
fn an_agent_reads_and_taps_the_app_run_with_agent_through_mcp() {
    let tmp = TempDir::new().unwrap();
    let app = fixture(tmp.path(), "flui");
    let target = tmp.path().join("target");

    let mut run = flui()
        .current_dir(&app)
        .env("CARGO_TARGET_DIR", &target)
        .env("CARGO_NET_OFFLINE", "true")
        .args(["--json", "run", "--agent", "--no-hot-reload"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let events = BufReader::new(run.stdout.take().unwrap());
    let mut ready = None;
    let mut acted = None;

    // The session is announced before the app builds; the MCP client then
    // launches `flui mcp` in the same project, which waits for the endpoint.
    let mut lines = events.lines();
    for line in lines.by_ref() {
        let event: Value = serde_json::from_str(&line.unwrap()).unwrap();
        if event["event"] == "run.agent.ready" {
            ready = Some(event);
            break;
        }
    }
    let ready = ready.expect("run.agent.ready");
    let session = std::path::PathBuf::from(ready["session"].as_str().unwrap());
    let session_text = std::fs::read_to_string(&session).unwrap();
    // A run that does not rebuild on saves serves no reload, and names no run endpoint.
    assert!(ready.get("run").is_none(), "{ready}");
    assert!(!session_text.contains("\"run\""), "{session_text}");
    assert!(
        !ready.to_string().contains(
            session_text
                .split("\"token\": \"")
                .nth(1)
                .unwrap()
                .split('"')
                .next()
                .unwrap()
        ),
        "the token stays out of the event stream"
    );

    let mut mcp = Mcp::start(&app, Some(&target), &[]);
    let windows = mcp.call("window_list", json!({}));
    assert_eq!(windows, Ok(json!({ "windows": ["w1@0001"] })));

    // No `window`: the app has exactly one.
    let tree = mcp
        .call("window_snapshot", json!({ "query": { "max_depth": 3 } }))
        .unwrap_or_else(|error| panic!("{error}"));
    let read = tree.as_str().expect("a tree is read as lines");
    assert!(read.starts_with("- button "), "{read}");

    let act = json!({ "target": { "element": "e1@0001" }, "action": "invoke" });
    mcp.call("element_perform_action", act)
        .unwrap_or_else(|error| panic!("{error}"));
    mcp.finish();

    for line in lines {
        let event: Value = serde_json::from_str(&line.unwrap()).unwrap();
        if event["event"] == "run.app.log"
            && event["line"].as_str().unwrap().starts_with("FIXTURE_ACTED")
        {
            acted = Some(event["line"].as_str().unwrap().to_owned());
        }
    }
    run.wait().unwrap();
    let acted = acted.expect("the app saw the act");
    assert!(acted.contains(r#""target":{"element":"w1/e1"}"#), "{acted}");
    assert!(!session.exists(), "the session file goes with the run");
}

/// A model that is let to starts the app, reads why it does not build, mends it, and drives it. The
/// app ends as the model lets it go, and with the server; a run of a person's is left alone.
#[cfg(unix)]
#[test]
fn a_model_starts_the_app_and_its_end_ends_it() {
    let tmp = TempDir::new().unwrap();
    let app = fixture(tmp.path(), "flui");
    let target = tmp.path().join("target");
    let main = app.join("src/main.rs");
    let builds = std::fs::read_to_string(&main).unwrap();
    let desktop = json!({ "target": "desktop" });
    let session = target.join("flui-agent.json");
    // One that ended may wait for a parent to ask how.
    let runs = |launched: &Value| {
        let pid = launched["app"]["pid"].as_u64().expect("its process");
        let state = if cfg!(target_os = "linux") {
            let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
            stat.rsplit_once(") ")
                .map_or_default(|(_, state)| state.to_owned())
        } else {
            let listed = Command::new("ps")
                .args(["-o", "stat=", "-p", &pid.to_string()])
                .output()
                .expect("run ps");
            String::from_utf8_lossy(&listed.stdout).trim().to_owned()
        };
        !state.is_empty() && !state.starts_with('Z')
    };
    let ends = |launched: &Value| {
        (0..50).any(|_| {
            let ended = !runs(launched);
            if !ended {
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            ended
        })
    };

    std::fs::write(
        &main,
        format!("{builds}\nfn broken() -> u32 {{ nowhere }}\n"),
    )
    .unwrap();
    let grant = ["--caps", "control", "--allow", "launch"];
    let mut mcp = Mcp::start(&app, Some(&target), &grant);
    let refused = mcp
        .call("app_launch", desktop.clone())
        .expect_err("it does not build");
    assert_eq!(refused["code"], "platform", "{refused}");
    let why = refused["message"].as_str().expect("a message");
    assert!(
        why.contains("`nowhere`") && why.contains("src/main.rs"),
        "{why}"
    );
    assert!(!session.exists(), "the run that failed is over");

    // An app that builds and ends as it starts leaves its last words.
    std::fs::write(&main, "fn main() { panic!(\"no way to start\") }\n").unwrap();
    let refused = mcp
        .call("app_launch", desktop.clone())
        .expect_err("it does not start");
    let why = refused["message"].as_str().expect("a message");
    assert!(
        why.contains("code 101") && why.contains("no way to start"),
        "{why}"
    );
    assert!(!session.exists(), "nothing is left to restart it");

    std::fs::write(&main, &builds).unwrap();
    let launched = mcp
        .call("app_launch", desktop.clone())
        .unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(launched["windows"], json!(["w1@0001"]), "{launched}");
    assert!(runs(&launched), "{launched}");
    let process = mcp.call("app_process", json!({})).expect("the run answers");
    assert_eq!(process["running"], true, "{process}");

    // Another server's model finds it running, and has no say over it.
    let mut other = Mcp::start(&app, Some(&target), &grant);
    let refused = other
        .call("app_launch", desktop.clone())
        .expect_err("it runs already");
    assert_eq!(refused["code"], "busy", "{refused}");
    other.call("session_close", json!({})).expect("let go");
    other.finish();
    assert!(runs(&launched), "it is not the other's to end");

    mcp.call("session_close", json!({})).expect("let go");
    assert!(ends(&launched), "{launched}");
    assert!(!session.exists(), "the session file goes with the run");

    // A person's run that still builds has no app to answer, and its session is not written over.
    let lock = std::fs::File::open(target.join("flui-agent.lock")).expect("the run's lock");
    lock.try_lock_shared().expect("the launched run let it go");
    let refused = mcp
        .call("app_launch", desktop.clone())
        .expect_err("a person's run builds");
    assert_eq!(refused["code"], "busy", "{refused}");
    assert_eq!(refused["retry"], "never", "{refused}");
    drop(lock);

    // An app may take its time to serve its first connection.
    let slow = "fn main() {\n    std::thread::sleep(std::time::Duration::from_secs(3));\n";
    std::fs::write(&main, builds.replacen("fn main() {\n", slow, 1)).unwrap();
    let again = mcp
        .call("app_launch", desktop)
        .unwrap_or_else(|error| panic!("{error}"));
    mcp.finish();
    assert!(ends(&again), "{again}");
    assert!(!session.exists(), "the session file goes with the server");
}

/// `flui mcp` reaches an Android app through the loopback port `adb forward` holds: the session
/// file names the port, and the conversation is the same as over a local endpoint. The test's
/// listener stands in for `adb`, which carries each connection to the app's abstract socket.
#[test]
fn mcp_reaches_an_android_app_through_its_forwarded_port() {
    use std::net::TcpListener;

    let tmp = TempDir::new().unwrap();
    let forwarded = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = forwarded.local_addr().unwrap().port();
    let token = "a5".repeat(32);
    let session = tmp.path().join("flui-agent.json");
    std::fs::write(
        &session,
        json!({
            "endpoint": { "forwarded": format!("127.0.0.1:{port}") },
            "token": token,
            // A run that ended lets go of the port, so the file names one that has not.
            "pid": std::process::id(),
        })
        .to_string(),
    )
    .unwrap();

    let app = std::thread::spawn(move || {
        let (stream, _) = forwarded.accept().unwrap();
        let mut writer = stream.try_clone().unwrap();
        let mut lines = BufReader::new(stream).lines();
        let hello = lines.next().unwrap().unwrap();
        assert!(hello.contains(&token), "the hello carries the token");
        let hello = json!({ "hello": {
            "protocol": PROTOCOL_VERSION,
            "epoch": "0000001",
            "capabilities": {
                "paths": [], "pointers": [], "captures": [], "methods": ["window.list"],
            },
        } });
        writeln!(writer, "{hello}").unwrap();
        let request: Value = serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap();
        assert_eq!(request["method"], "window.list");
        writeln!(
            writer,
            r#"{{"id":{},"result":{{"windows":["w1"]}}}}"#,
            request["id"]
        )
        .unwrap();
    });

    let session = session.to_str().expect("UTF-8");
    let mut mcp = Mcp::start(tmp.path(), None, &["--session", session]);
    let windows = mcp.call("window_list", json!({}));
    assert_eq!(windows, Ok(json!({ "windows": ["w1@0001"] })));
    mcp.finish();
    app.join().expect("the app answered");
}
