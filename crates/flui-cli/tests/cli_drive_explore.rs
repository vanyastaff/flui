//! `flui drive explore`: what it refuses before it builds anything, and, on a machine with a desktop, the
//! failure it finds in a counter that has one.

use std::path::Path;
use std::process::{Command, Output};
#[cfg(unix)]
use std::time::{Duration, Instant};

use serde_json::Value;
use tempfile::TempDir;

use super::cli_live_agent::{counter_project, flui, on_the_desktop};

fn explore(project: &Path, args: &[&str]) -> Output {
    flui()
        .current_dir(project)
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
            &["-o", "tests/expect.rs"],
            "no test is named after tests/expect.rs",
        ),
        (&["--session", "s.json"], "goes through no session"),
        (&["--launch", "Launch::headless(app)"], "--output"),
        (&["--avoid", "name=Delete,first"], "not by where it stands"),
        (&["--avoid", "colour=red"], "is not a locator's criterion"),
        (&["--for", "soon"], "expected a time above zero"),
        (&["--example", "shop", "--package", "shop"], "--package"),
    ];
    for (args, why) in rows {
        let refused = explore(dir.path(), args);
        let said = String::from_utf8_lossy(&refused.stderr);
        assert_eq!(refused.status.code(), Some(2), "{args:?}: {said}");
        assert!(said.contains(why), "{args:?}: {said}");
    }
    std::fs::write(dir.path().join("notes.txt"), "").expect("write a file");
    let nowhere = explore(dir.path(), &["-o", "notes.txt/basket.rs"]);
    let said = String::from_utf8_lossy(&nowhere.stderr);
    assert!(said.contains("could not make notes.txt"), "{said}");
    let nothing = explore(dir.path(), &["-o", "ui/tests/basket.rs"]);
    let said = String::from_utf8_lossy(&nothing.stderr);
    assert!(said.contains("not a FLUI project"), "{said}");
    let is_left = dir.path().join("ui").exists();
    assert!(!is_left, "a directory was left of a test that nobody wrote");
}

/// A counter that panics once it counts to three is explored: the presses of its one button that make three are
/// what is left, and they are written as a test of the project. Nothing is found where the button is left alone.
#[test]
fn a_counter_that_fails_at_three_is_found() {
    const TEST: &str = "a_counter_that_fails_at_three_is_found";
    if !on_the_desktop(TEST) {
        return;
    }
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

    let found = explore(&project, &["--json", "-o", "tests/three.rs"]);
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
        &["--steps", "20", "--avoid", "role=button,name=Increment"],
    );
    let said = String::from_utf8_lossy(&clean.stdout);
    assert_eq!(clean.status.code(), Some(0), "{said}");
    assert!(said.contains("seed 0"), "{said}");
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
