//! `flui drive explore`: what it refuses before it builds anything, and, on a machine with a desktop, the
//! failure it finds in a counter that has one.

use std::path::Path;
use std::process::{Command, Output};
#[cfg(unix)]
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tempfile::TempDir;

use super::cli_live_agent::{
    CounterTarget, Edits, connect, count, counter_project, flui, launch, on_the_desktop,
};

/// `flui drive explore` of `project`, built into `target_dir`.
fn explore(project: &Path, target_dir: &Path, args: &[&str]) -> Output {
    flui()
        .current_dir(project)
        .env("CARGO_TARGET_DIR", target_dir)
        .args(["drive", "explore"])
        .args(args)
        .output()
        .expect("run flui")
}

/// What cannot be done is said at once, not after a build and the search: here is no project to build, which
/// is what every line below would otherwise come to.
#[test]
fn what_cannot_be_kept_is_refused_before_the_build() {
    let dir = TempDir::new().expect("a directory");
    std::fs::write(dir.path().join("basket_2.rs"), "// edited").expect("write a test");
    let rows: [(&[&str], &str); 10] = [
        (
            &["-o", "basket.rs", "--failures", "2"],
            "basket_2.rs is there already",
        ),
        (&["-o", "7.rs"], "no test is named after 7.rs"),
        // Words the language or the test itself takes.
        (&["-o", "type.rs"], "no test is named after type.rs"),
        (
            &["-o", "tests/each.rs"],
            "no test is named after tests/each.rs",
        ),
        (&["--session", "s.json"], "goes through no session"),
        (&["--launch", "Launch::headless(app)"], "--output"),
        (&["--avoid", "name=Delete,first"], "not by where it stands"),
        (&["--avoid", "colour=red"], "is not a locator's criterion"),
        (&["--for", "soon"], "expected a time above zero"),
        (&["--example", "shop", "--package", "shop"], "--package"),
    ];
    for (args, why) in rows {
        let refused = explore(dir.path(), dir.path(), args);
        let said = String::from_utf8_lossy(&refused.stderr);
        assert_eq!(refused.status.code(), Some(2), "{args:?}: {said}");
        assert!(said.contains(why), "{args:?}: {said}");
    }
    std::fs::write(dir.path().join("notes.txt"), "").expect("write a file");
    let nowhere = explore(dir.path(), dir.path(), &["-o", "notes.txt/basket.rs"]);
    let said = String::from_utf8_lossy(&nowhere.stderr);
    assert!(said.contains("could not make notes.txt"), "{said}");
    let nothing = explore(dir.path(), dir.path(), &["-o", "ui/tests/basket.rs"]);
    let said = String::from_utf8_lossy(&nothing.stderr);
    assert!(said.contains("not a FLUI project"), "{said}");
    let is_left = dir.path().join("ui").exists();
    assert!(!is_left, "a directory was left of a test that nobody wrote");
}

/// A counter that panics once it counts to three is explored: the presses of its one button that make three are
/// what is left, and they are written as a test of the project. Nothing is found where the button is left alone.
/// A run of the app answers a client the same, and its own app counts none of it.
#[test]
fn a_counter_that_fails_at_three_is_found() {
    const TEST: &str = "a_counter_that_fails_at_three_is_found";
    if !on_the_desktop(TEST) {
        return;
    }
    let target = CounterTarget::hold();
    let workdir = TempDir::new().expect("scaffold workdir");
    let project = counter_project(workdir.path(), "flui_explored");
    let lib = project.join("src/lib.rs");
    let counter = std::fs::read_to_string(&lib).expect("read the counter's library");
    let failing = counter.replacen(
        "count.update(ctx, |n| *n += 1)",
        "count.update(ctx, |n| { *n += 1; assert!(*n < 3, \"three is too many\") })",
        1,
    );
    assert_ne!(failing, counter, "the counter counts");
    std::fs::write(&lib, failing).expect("save the counter");

    let found = explore(&project, target.dir(), &["--json", "-o", "tests/three.rs"]);
    let said = String::from_utf8_lossy(&found.stderr);
    assert_eq!(found.status.code(), Some(1), "{said}");
    let events: Vec<Value> = String::from_utf8_lossy(&found.stdout)
        .lines()
        .map(|line| serde_json::from_str(line).expect("each line of the output is an event"))
        .collect();
    let event = |name: &str| {
        let found = events.iter().find(|event| event["event"] == name);
        found.unwrap_or_else(|| panic!("no {name} among {events:?}"))
    };
    let explored = event("drive.exploration");
    let steps = explored["found"][0]["steps"].as_array().map_or(0, Vec::len);
    // A double tap presses twice.
    assert!((2..=3).contains(&steps), "{explored}");
    assert_eq!(event("drive.test")["name"], "three", "{events:?}");
    let test = std::fs::read_to_string(project.join("tests/three.rs")).expect("the test");
    assert!(test.contains("fn three()"), "{test}");
    assert!(test.contains("CARGO_BIN_EXE_flui_explored"), "{test}");

    let clean = explore(
        &project,
        target.dir(),
        &["--steps", "20", "--avoid", "role=button,name=Increment"],
    );
    let said = String::from_utf8_lossy(&clean.stdout);
    assert_eq!(clean.status.code(), Some(0), "{said}");
    assert!(said.contains("seed 0"), "{said}");

    // A run with an agent explores the same sources for its client, and answers the same.
    let (received, _run, started) = launch(&project, "desktop", Edits::Reloaded, &[target.env()]);
    started.unwrap_or_else(|message| panic!("{message}"));
    let mut mcp = connect(&project, Some(target.dir()), &received);
    let mut asked = |params: Value| {
        mcp.call("app_explore", params.clone())
            .unwrap_or_else(|error| panic!("{params}: {error}"))
    };
    let told = asked(json!({ "seconds": 120 }));
    let written = told["found"]["test"].as_str().expect("a test");
    assert_eq!(
        written.replace("what_an_exploration_found", "three"),
        test,
        "{told}"
    );
    let told = asked(json!({ "seconds": 120, "keyboard": true }));
    let steps = told["found"]["steps"].to_string();
    assert!(steps.contains("press"), "{told}");
    assert!(!steps.contains("tap"), "{told}");
    let left_alone = json!([{ "role": "button", "name": "Increment" }]);
    let told = asked(json!({ "seconds": 3, "avoid": left_alone }));
    assert_eq!(told["found"], Value::Null, "{told}");
    let tree = mcp.tree().expect("the app of the run goes on");
    assert_eq!(count(&tree), Some(0), "none of it was done to that app");
}

/// A workspace with a stand-in for FLUI and the member `shop`, whose program is `main` and whose manifest
/// and `flui.toml` end in what is given.
fn a_shop(main: &str, manifest: &str, config: &str) -> TempDir {
    let workspace = TempDir::new().expect("a directory");
    let write = |path: &str, text: &str| {
        let path = workspace.path().join(path);
        std::fs::create_dir_all(path.parent().expect("a directory")).expect("the directory");
        std::fs::write(path, text).expect("a file of the workspace");
    };
    let member = |name: &str, rest: &str| {
        format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n{rest}")
    };
    write(
        "Cargo.toml",
        "[workspace]\nresolver = \"3\"\nmembers = [\"flui\", \"flui-native\", \"shop\"]\n",
    );
    write(
        "flui/Cargo.toml",
        &member(
            "flui",
            "[dependencies]\nflui-native = { path = \"../flui-native\" }\n",
        ),
    );
    write("flui/src/lib.rs", "use flui_native as _;\n");
    write(
        "flui-native/Cargo.toml",
        &member("flui-native", "[features]\nsingle-instance = []\n"),
    );
    write("flui-native/src/lib.rs", "");
    write(
        "shop/Cargo.toml",
        &member(
            "shop",
            &format!("[dependencies]\nflui = {{ path = \"../flui\" }}\n{manifest}"),
        ),
    );
    write("shop/src/main.rs", main);
    write(
        "shop/flui.toml",
        &format!(
            "[app]\nname = \"shop\"\nversion = \"0.1.0\"\nid = \"com.example.shop\"\n{config}"
        ),
    );
    workspace
}

/// `flui drive explore` in the root of `workspace`, which builds into its `target`.
fn explore_the_workspace(workspace: &TempDir) -> Command {
    let mut command = Command::new(assert_cmd::cargo::cargo_bin!("flui"));
    command
        .current_dir(workspace.path())
        .env("CARGO_NET_OFFLINE", "true")
        .env("CARGO_TARGET_DIR", "target")
        .args(["--json", "drive", "explore"]);
    command
}

/// What `flui run` in a member's directory refuses to start is refused from the workspace's root as well, by
/// that member's own files and before it is built.
#[test]
fn a_member_that_cannot_run_is_refused_before_the_build() {
    let mut rows = vec![(
        "",
        "[platforms.android]\nmin = 21\n",
        "[platforms.android] min = 21 is below FLUI's floor for android",
    )];
    if cfg!(any(target_os = "linux", windows)) {
        rows.push((
            "[package.metadata.flui.declares]\nschema = 3\nurl-schemes = [\"notes\"]\n",
            "",
            "`notes:` links",
        ));
    }
    for (manifest, config, why) in rows {
        let workspace = a_shop("fn main() {}\n", manifest, config);
        let refused = explore_the_workspace(&workspace)
            .args(["--package", "shop"])
            .output()
            .expect("run flui");
        let said = String::from_utf8_lossy(&refused.stderr);
        assert!(!refused.status.success(), "{why}: {said}");
        assert!(said.contains(why), "{why}: {said}");
        assert!(!said.contains("does not build"), "{why}: {said}");
        let built = workspace.path().join("target/debug");
        assert!(!built.exists(), "{why}: it was built first");
    }
}

/// The app of a member, or an example of it, is explored from the workspace's root as a run of it in its own
/// directory starts it: there, with that member's identifier and assets. While it is starting, Ctrl-C ends the
/// command and the app, and what the app prints is no part of the answer. A test that would not run where it is
/// to be kept is told of before the search.
#[cfg(unix)]
#[test]
fn a_member_s_app_is_started_as_its_own_and_ended_by_ctrl_c() {
    // Says how it was started, and serves nothing.
    const MAIN: &str = r#"
use flui as _;
fn main() {
    println!("NOISE OF THE APP");
    let assets = std::env::var("FLUI_ASSET_ROOT").unwrap_or_default();
    let started = [&std::process::id().to_string(), option_env!("FLUI_APP_ID").unwrap_or_default(), &assets];
    std::fs::write("started.part", started.join("\n")).expect("say it started");
    std::fs::rename("started.part", "started").expect("say it started");
    std::thread::sleep(std::time::Duration::from_secs(600));
}
"#;

    let workspace = a_shop(MAIN, "", "");
    let shop = workspace
        .path()
        .canonicalize()
        .expect("its path")
        .join("shop");
    std::fs::create_dir(shop.join("examples")).expect("a directory");
    std::fs::write(shop.join("examples/till.rs"), MAIN).expect("an example");
    let kept_in = format!("keep the test in {}", shop.join("tests").display());

    let said = start_and_interrupt(&workspace, &shop, &["--package", "shop", "-o", "basket.rs"]);
    assert!(said.contains(&kept_in), "{said}");
    let said = start_and_interrupt(
        &workspace,
        &shop,
        &["--example", "till", "-o", "shop/tests/basket.rs"],
    );
    assert!(!said.contains(&kept_in), "{said}");
    assert!(
        !shop.join("target").exists(),
        "it is built where it always is"
    );
}

/// Explores what `unit` names in `shop` from the root of `workspace`, looks at how its app was started, and ends
/// it by Ctrl-C while it is starting. What the command said on standard error.
#[cfg(unix)]
fn start_and_interrupt(workspace: &TempDir, shop: &Path, unit: &[&str]) -> String {
    /// The command, ended with the test, and with it the app it started.
    struct Running(std::process::Child);

    impl Drop for Running {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    // Files, so that the command never waits for the test to read.
    let (told, said) = (shop.join("told"), shop.join("said"));
    let file = |path: &Path| std::fs::File::create(path).expect("a file of the test's own");
    let read = |path: &Path| std::fs::read_to_string(path).expect("what the command wrote");
    let command = explore_the_workspace(workspace)
        .args(unit)
        .stdout(file(&told))
        .stderr(file(&said))
        .spawn();
    let mut command = Running(command.expect("run flui"));
    let since = Instant::now();
    let saying = shop.join("started");
    let started = loop {
        if let Ok(started) = std::fs::read_to_string(&saying) {
            break started;
        }
        let ended = command.0.try_wait().expect("its state");
        assert!(ended.is_none(), "{unit:?}: no app started: {}", read(&said));
        assert!(
            since.elapsed() < Duration::from_mins(2),
            "{unit:?}: no app started"
        );
        std::thread::sleep(Duration::from_millis(20));
    };
    std::fs::remove_file(&saying).expect("what one app said is not what the next says");
    let [app, id, assets] = started.lines().collect::<Vec<_>>()[..] else {
        panic!("{unit:?}: three lines: {started}");
    };
    assert_eq!(id, "com.example.shop", "{unit:?}");
    let assets = Path::new(assets).canonicalize().ok();
    assert_eq!(assets.as_deref(), Some(shop), "{unit:?}");

    let asked = Instant::now();
    let pid = rustix::process::Pid::from_child(&command.0);
    rustix::process::kill_process(pid, rustix::process::Signal::INT).expect("signalled");
    let ended = command.0.wait().expect("the command ends");
    assert_eq!(ended.code(), Some(130), "{unit:?}: {}", read(&said));
    // Without the word it would wait for the app as long as an app may take to start.
    let waited = asked.elapsed();
    assert!(waited < Duration::from_secs(20), "{unit:?}: {waited:?}");
    let told = read(&told);
    assert!(!told.contains("NOISE"), "{unit:?}: {told}");
    assert!(told.contains("drive.exploration"), "{unit:?}: {told}");
    let app = rustix::process::Pid::from_raw(app.parse().expect("a process id"));
    let app = app.expect("a process id");
    let since = Instant::now();
    while rustix::process::test_kill_process(app).is_ok() {
        assert!(
            since.elapsed() < Duration::from_secs(10),
            "{unit:?}: the app goes on"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    read(&said)
}

/// `flui run --agent` of `shop` in `workspace`, once its app runs. Its own process group, ended with the test.
#[cfg(unix)]
struct AgentRun {
    child: std::process::Child,
    events: std::path::PathBuf,
}

#[cfg(unix)]
impl AgentRun {
    fn start(workspace: &TempDir) -> Self {
        let events = workspace.path().join("events");
        let file = |name: &str| {
            std::fs::File::create(workspace.path().join(name)).expect("a file of the test's own")
        };
        let mut command = in_the_shop(workspace);
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        command
            .args(["--json", "run", "--agent", "--no-build-overlay"])
            .stdin(std::process::Stdio::null())
            .stdout(file("events"))
            .stderr(file("said"));
        let child = command.spawn().expect("run flui");
        let mut run = Self { child, events };
        run.until("the app runs", |events| events.contains("run.app.start"));
        run
    }

    /// Waits until `holds` of the events written so far.
    fn until(&mut self, what: &str, holds: impl Fn(&str) -> bool) {
        within(Duration::from_mins(2), what, || {
            holds(&std::fs::read_to_string(&self.events).unwrap_or_default())
        });
    }

    /// Ends it as Ctrl-C does, and waits for that.
    fn interrupt(&mut self) {
        let group = rustix::process::Pid::from_child(&self.child);
        rustix::process::kill_process_group(group, rustix::process::Signal::INT)
            .expect("signalled");
        self.child.wait().expect("it ends");
    }
}

#[cfg(unix)]
impl Drop for AgentRun {
    fn drop(&mut self) {
        let group = rustix::process::Pid::from_child(&self.child);
        let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
        let _ = self.child.wait();
    }
}

/// `flui` in the directory of `shop`, which builds into the workspace's `target`.
#[cfg(unix)]
fn in_the_shop(workspace: &TempDir) -> Command {
    let mut command = flui();
    command
        .current_dir(workspace.path().join("shop"))
        .env("CARGO_NET_OFFLINE", "true")
        .env("CARGO_TARGET_DIR", workspace.path().join("target"))
        .env_remove("FLUI_AGENT_ENDPOINT")
        .env_remove("FLUI_AGENT_TOKEN");
    command
}

#[cfg(unix)]
fn within(limit: Duration, what: &str, mut holds: impl FnMut() -> bool) {
    let since = Instant::now();
    while !holds() {
        assert!(since.elapsed() < limit, "not in {limit:?}: {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// A run of the app is asked to explore it, and what the exploration's own processes and builds come to is told
/// as that, never as the app or the run being gone. A client that goes, and a run that ends, take the build
/// under way with them.
#[cfg(unix)]
#[test]
fn a_run_answers_for_what_it_explores() {
    // Started by a driver it leaves at once, with the code its file names; by the run it stays.
    const MAIN: &str = r#"
use flui as _;
fn main() {
    if std::env::var_os("FLUI_AGENT_EXIT_ON_DISCONNECT").is_some() {
        let code = std::fs::read_to_string("../code").expect("the code to leave with");
        std::process::exit(code.parse().expect("a number"));
    }
    std::thread::sleep(std::time::Duration::from_secs(600));
}
"#;
    // While there is a file `slow` in the workspace, it says that it began and goes on.
    const BUILD: &str = r#"
fn main() {
    println!("cargo::rerun-if-changed=../slow");
    if std::path::Path::new("../slow").exists() {
        std::fs::write("../building.part", std::process::id().to_string()).expect("say it began");
        std::fs::rename("../building.part", "../building").expect("say it began");
        std::thread::sleep(std::time::Duration::from_secs(600));
    }
}
"#;
    let workspace = a_shop(MAIN, "", "");
    let at = |name: &str| workspace.path().join(name);
    std::fs::write(at("shop/build.rs"), BUILD).expect("a build script");
    let mut run = AgentRun::start(&workspace);
    let explore = || {
        let mut command = in_the_shop(&workspace);
        command.args(["--json", "drive", "app", "explore"]);
        command
    };

    for code in ["101", "0"] {
        std::fs::write(at("code"), code).expect("the code to leave with");
        let answered = explore().output().expect("run flui");
        let said = String::from_utf8_lossy(&answered.stdout);
        assert!(!answered.status.success(), "{code}: {said}");
        let refusal = said
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).expect("an event"))
            .find_map(|mut event| event.get_mut("error").map(Value::take))
            .unwrap_or_else(|| panic!("{code}: no refusal in {said}"));
        assert_eq!(refusal["code"], "platform", "{refusal}");
        assert_eq!(refusal["retry"], "never", "{refusal}");
        let why = refusal["message"].as_str().unwrap_or_default();
        assert!(why.contains("the app cannot be explored"), "{why}");
        assert!(why.contains(&format!("exit code {code}")), "{why}");
    }
    let events = std::fs::read_to_string(&run.events).expect("the run's events");
    assert_eq!(events.matches("run.build.start").count(), 1, "{events}");
    assert_eq!(
        events.matches("run.explore.build.done").count(),
        2,
        "{events}"
    );

    let begun = || {
        let mut began = None;
        within(Duration::from_mins(2), "a build began", || {
            began = std::fs::read_to_string(at("building")).ok();
            began.is_some()
        });
        std::fs::remove_file(at("building"))
            .expect("what one build said is not what the next says");
        let pid = began.unwrap_or_default().parse().expect("a process id");
        rustix::process::Pid::from_raw(pid).expect("a process id")
    };
    let ends = |build: rustix::process::Pid| {
        within(Duration::from_secs(20), "the build ended", || {
            rustix::process::test_kill_process(build).is_err()
        });
    };
    std::fs::write(at("slow"), "").expect("the builds are slow from here on");
    let mut gone = explore()
        .stdout(std::process::Stdio::null())
        .spawn()
        .expect("run flui");
    let build = begun();
    gone.kill().expect("the client goes");
    gone.wait().expect("the client went");
    ends(build);

    let waits = explore()
        .stdout(std::process::Stdio::piped())
        .spawn()
        .expect("run flui");
    let build = begun();
    // The run builds for this one, and waits for the directory both build in.
    let reloads = in_the_shop(&workspace)
        .args([
            "--json",
            "drive",
            "app",
            "reload",
            "--at-least",
            "process_restart",
        ])
        .stdout(std::process::Stdio::piped())
        .spawn()
        .expect("run flui");
    run.until("the run builds again", |events| {
        events.matches("run.build.start").count() == 2
    });
    run.interrupt();
    ends(build);
    for (client, why) in [
        (waits, "the run ended before the exploration did"),
        (reloads, "the run ended before the reload did"),
    ] {
        let answered = client.wait_with_output().expect("the client ends");
        let said = String::from_utf8_lossy(&answered.stdout);
        assert!(said.contains("shutting_down"), "{said}");
        assert!(said.contains(why), "{said}");
    }
}
