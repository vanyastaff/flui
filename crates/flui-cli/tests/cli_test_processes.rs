//! `flui test` runs each test in a process of its own: which tests run, in what order, and what a
//! run says of one that hangs, aborts or is run again.

#[cfg(unix)]
use std::io::{BufRead as _, BufReader};
use std::path::Path;
#[cfg(unix)]
use std::process::Stdio;
use std::time::{Duration, Instant};

use assert_cmd::cargo::cargo_bin_cmd;
use serde_json::Value;
use tempfile::TempDir;

/// A package `app` with no dependencies that holds `files`, each a path and its content.
pub(crate) fn package(files: &[(&str, &str)]) -> TempDir {
    let dir = TempDir::new().expect("a scratch directory");
    let manifest =
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[workspace]\n";
    for (path, content) in [("Cargo.toml", manifest), ("src/lib.rs", "")]
        .iter()
        .chain(files)
    {
        let path = dir.path().join(path);
        std::fs::create_dir_all(path.parent().expect("a directory")).expect("its directory");
        std::fs::write(path, content).expect("a file");
    }
    dir
}

/// What `flui --json test` said of a run.
#[derive(Debug)]
pub(crate) struct Run {
    events: Vec<Value>,
    pub(crate) stderr: String,
    pub(crate) code: Option<i32>,
}

impl Run {
    pub(crate) fn events(&self, kind: &str) -> Vec<&Value> {
        self.events
            .iter()
            .filter(|event| event["event"] == kind)
            .collect()
    }

    /// The one event of `kind`.
    pub(crate) fn only(&self, kind: &str) -> &Value {
        let [event] = self.events(kind)[..] else {
            panic!("one {kind}: {self:#?}");
        };
        event
    }

    /// Each test's name and end, in the order they ended.
    pub(crate) fn cases(&self) -> Vec<(&str, &str)> {
        self.events("test.case")
            .into_iter()
            .map(|case| (text(&case["name"]), text(&case["outcome"])))
            .collect()
    }

    /// What the failed test `name` printed.
    fn failure(&self, name: &str) -> &str {
        self.events("test.failure")
            .into_iter()
            .find(|failure| failure["name"] == name)
            .map_or_else(
                || panic!("{name} failed: {self:#?}"),
                |failure| text(&failure["output"]),
            )
    }
}

pub(crate) fn text(value: &Value) -> &str {
    value
        .as_str()
        .unwrap_or_else(|| panic!("a text, not {value}"))
}

/// `flui` in `package`, which builds into the package's own `target` and is told nothing by the shell of
/// goldens, CI or the threads of a test.
pub(crate) fn flui(package: &Path) -> assert_cmd::Command {
    let mut flui = cargo_bin_cmd!("flui");
    flui.current_dir(package)
        .env("CARGO_TARGET_DIR", package.join("target"));
    for variable in [
        "CARGO_BUILD_TARGET_DIR",
        "CI",
        "FLUI_BLESS",
        "FLUI_GOLDENS",
        "FLUI_NON_INTERACTIVE",
        "FLUI_REQUIRE_GOLDENS",
        "RUST_TEST_THREADS",
    ] {
        flui.env_remove(variable);
    }
    flui
}

/// `flui --json test` with `args` in `package`, with the variables `envs`.
pub(crate) fn run_with(package: &Path, args: &[&str], envs: &[(&str, &str)]) -> Run {
    let output = flui(package)
        .args(["--json", "test"])
        .args(args)
        // The tests read what cargo prints, which CI asks it to colour.
        .env("CARGO_TERM_COLOR", "never")
        .envs(envs.iter().copied())
        .output()
        .expect("flui runs");
    Run {
        events: String::from_utf8_lossy(&output.stdout)
            .lines()
            .map(|line| serde_json::from_str(line).unwrap_or_else(|_| panic!("an event: {line}")))
            .collect(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        code: output.status.code(),
    }
}

pub(crate) fn run(package: &Path, args: &[&str]) -> Run {
    run_with(package, args, &[])
}

/// Waits for the process whose id is in `file` to be gone.
#[cfg(unix)]
pub(crate) fn assert_ends(file: &Path) {
    let process = std::fs::read_to_string(file).expect("the test wrote its process's id");
    let deadline = Instant::now() + Duration::from_secs(10);
    let is_alive = || {
        std::process::Command::new("kill")
            .args(["-0", process.trim()])
            .stderr(Stdio::null())
            .status()
            .expect("kill runs")
            .success()
    };
    while is_alive() {
        assert!(
            Instant::now() < deadline,
            "process {process} is left behind"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// A test that hangs, with a process it started where the host has `sleep`.
pub(crate) const HANGS: &str = r#"
#[test]
fn hangs() {
    println!("before it hung");
    if cfg!(unix) {
        let left = std::process::Command::new("sleep").arg("120").spawn().expect("a process");
        std::fs::write("left.pid", left.id().to_string()).expect("its id");
    }
    std::thread::sleep(std::time::Duration::from_secs(120));
}
"#;

/// A test that hangs is stopped at its limit with the process it started, and is told as that, with
/// what it printed; the tests beside it end as they would alone.
#[test]
fn a_test_that_hangs_is_stopped_alone_with_what_it_started() {
    let package = package(&[(
        "src/lib.rs",
        &format!("{HANGS}\n#[test]\nfn passes() {{}}\n"),
    )]);
    let started = Instant::now();
    let run = run(package.path(), &["--timeout", "5"]);
    assert!(started.elapsed() < Duration::from_secs(110), "{run:#?}");
    assert_eq!(run.code, Some(4), "{run:#?}");
    let mut cases = run.cases();
    cases.sort_unstable();
    assert_eq!(cases, [("hangs", "timed_out"), ("passes", "passed")]);
    let printed = run.failure("hangs");
    assert!(
        printed.starts_with("before it hung") && printed.ends_with("it was stopped after 5 s"),
        "{printed}"
    );
    #[cfg(unix)]
    assert_ends(&package.path().join("left.pid"));
}

/// Ctrl-C stops the test under way with what it started; the run says what ran before, and ends as
/// interrupted rather than failed.
#[cfg(unix)]
#[test]
fn an_interrupted_run_stops_its_tests_and_says_what_ran() {
    let package = package(&[(
        "src/lib.rs",
        &format!("#[test]\nfn a_passes() {{}}\n{HANGS}"),
    )]);
    let mut flui = std::process::Command::new(assert_cmd::cargo::cargo_bin!("flui"))
        .current_dir(package.path())
        .args(["--json", "test", "-j", "1"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("flui runs");
    let pid_file = package.path().join("left.pid");
    let deadline = Instant::now() + Duration::from_secs(60);
    while std::fs::read_to_string(&pid_file).map_or(true, |id| id.trim().is_empty()) {
        assert!(
            Instant::now() < deadline,
            "the test that hangs did not start"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    let status = std::process::Command::new("kill")
        .args(["-INT", &flui.id().to_string()])
        .status()
        .expect("kill runs");
    assert!(status.success());
    let output = BufReader::new(flui.stdout.take().expect("its output"));
    let events: Vec<Value> = output
        .lines()
        .map(|line| serde_json::from_str(&line.expect("a line")).expect("an event"))
        .collect();
    let code = flui.wait().expect("flui ends").code();
    let run = Run {
        events,
        stderr: String::new(),
        code,
    };
    assert_eq!(run.code, Some(130), "{run:#?}");
    assert_eq!(run.cases(), [("a_passes", "passed")]);
    let done = run.only("test.done");
    assert_eq!(
        (&done["ok"], &done["exit_code"]),
        (&false.into(), &130.into())
    );
    assert_ends(&pid_file);
}

/// A `flui` that is killed can end nothing, and its test ends all the same, with what it started.
#[cfg(unix)]
#[test]
fn a_test_does_not_outlive_a_killed_flui() {
    let package = package(&[("src/lib.rs", HANGS)]);
    let mut flui = std::process::Command::new(assert_cmd::cargo::cargo_bin!("flui"))
        .current_dir(package.path())
        .args(["--json", "test"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("flui runs");
    let pid_file = package.path().join("left.pid");
    let deadline = Instant::now() + Duration::from_secs(60);
    while std::fs::read_to_string(&pid_file).map_or(true, |id| id.trim().is_empty()) {
        let ended = flui.try_wait().expect("it is this process's child");
        assert_eq!(ended, None, "flui ended before the test that hangs started");
        assert!(
            Instant::now() < deadline,
            "the test that hangs did not start"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    flui.kill().expect("flui runs until it is killed");
    flui.wait().expect("it is gone");
    assert_ends(&pid_file);
}

/// A test that aborts fails alone, with how its process ended.
#[test]
fn a_test_that_aborts_fails_alone() {
    let package = package(&[(
        "src/lib.rs",
        "#[test]\nfn aborts() {\n    println!(\"about to\");\n    std::process::abort();\n}\n\n\
         #[test]\nfn passes() {}\n",
    )]);
    let run = run(package.path(), &["-j", "1"]);
    assert_eq!(run.code, Some(4), "{run:#?}");
    assert_eq!(run.cases(), [("aborts", "failed"), ("passes", "passed")]);
    let printed = run.failure("aborts");
    assert!(
        printed.starts_with("about to") && printed.contains("its process ended early"),
        "{printed}"
    );
}

/// The tests that failed run first the next time and alone under `--failed`, a documentation
/// example among them, until they pass.
#[test]
fn the_tests_that_failed_run_first_and_alone_under_failed() {
    let package = package(&[
        (
            "src/lib.rs",
            r#"/// ```
/// assert!(std::env::var_os("MENDED").is_some());
/// ```
pub fn example() {}

/// ```
/// app::passes();
/// ```
pub fn passes() {}

#[test]
fn a() {}

#[test]
fn z() { assert!(std::env::var_os("MENDED").is_some()); }
"#,
        ),
        ("tests/other.rs", "#[test]\nfn b() {}\n"),
    ]);
    let names = |run: &Run| -> Vec<String> {
        run.cases()
            .into_iter()
            .map(|(name, _)| match name.split_once(" - ") {
                Some((_, item)) => item.split(' ').next().unwrap_or_default().to_owned(),
                None => name.to_owned(),
            })
            .collect()
    };
    let one = ["-j", "1"];
    let failed = ["-j", "1", "--failed"];
    let mended = [("MENDED", "1")];

    let first = run(package.path(), &one);
    assert_eq!(names(&first)[..3], ["a", "z", "b"], "{first:#?}");
    assert_eq!(first.code, Some(4));
    let second = run(package.path(), &one);
    assert_eq!(names(&second)[..3], ["z", "a", "b"], "{second:#?}");
    let alone = run(package.path(), &failed);
    assert_eq!(names(&alone), ["z", "example"], "{alone:#?}");
    assert_eq!(alone.code, Some(4));
    // Another test that passes forgets neither.
    assert_eq!(run(package.path(), &["--integration"]).code, Some(0));
    let passing = run_with(package.path(), &failed, &mended);
    assert_eq!(names(&passing), ["z", "example"], "{passing:#?}");
    assert_eq!(passing.code, Some(0));
    let none = run(package.path(), &failed);
    assert_eq!((names(&none).len(), none.code), (0, Some(0)), "{none:#?}");
}

/// A test that failed runs again as often as asked, and how often it ran is told.
#[test]
fn a_test_run_again_is_told_with_its_attempts() {
    // It passes on its third run.
    let package = package(&[(
        "src/lib.rs",
        r#"#[test]
fn flaky() {
    let ran = std::fs::read_to_string("ran").unwrap_or_default() + ".";
    std::fs::write("ran", &ran).expect("a file");
    assert_eq!(ran.len(), 3);
}
"#,
    )]);
    for (retries, code, outcome, attempts) in [("1", 4, "failed", 2), ("5", 0, "passed", 1)] {
        let run = run(package.path(), &["--retries", retries]);
        assert_eq!(run.code, Some(code), "{run:#?}");
        let case = run.only("test.case");
        assert_eq!(case["outcome"], outcome, "{case}");
        assert_eq!(case["attempts"].as_u64().unwrap_or(1), attempts, "{case}");
    }
    std::fs::remove_file(package.path().join("ran")).expect("the count");
    let run = run(package.path(), &["--retries", "2"]);
    assert_eq!(run.code, Some(0), "{run:#?}");
    assert_eq!(run.only("test.case")["attempts"], 3);
}

/// The parts of a run together hold each test once.
#[test]
fn the_parts_of_a_run_hold_each_test_once() {
    let package = package(&[
        (
            "src/lib.rs",
            "/// ```\n/// app::one();\n/// ```\npub fn one() {}\n\
             #[test]\nfn a() {}\n#[test]\nfn b() {}\n#[test]\nfn c() {}\n",
        ),
        ("tests/other.rs", "#[test]\nfn d() {}\n#[test]\nfn e() {}\n"),
    ]);
    let mut held = Vec::new();
    for part in ["1/3", "2/3", "3/3", "9/9"] {
        let run = run(package.path(), &["--shard", part]);
        assert_eq!(run.code, Some(0), "{part}: {run:#?}");
        let mut names: Vec<String> = run
            .cases()
            .into_iter()
            .map(|(name, _)| name.split(' ').next_back().unwrap_or_default().to_owned())
            .collect();
        if part == "9/9" {
            assert_eq!(names, [""; 0], "a part may be empty");
        }
        held.append(&mut names);
    }
    held.sort_unstable();
    assert_eq!(held, ["1)", "a", "b", "c", "d", "e"]);
    for part in ["0/3", "4/3", "1", "1/0"] {
        assert_eq!(
            run(package.path(), &["--shard", part]).code,
            Some(2),
            "{part}"
        );
    }
}

/// `--fail-fast` starts nothing after a failure, documentation examples included.
#[test]
fn a_run_told_to_fail_fast_starts_nothing_after_a_failure() {
    let package = package(&[(
        "src/lib.rs",
        "/// ```\n/// app::one();\n/// ```\npub fn one() {}\n\
         #[test]\nfn a() {}\n#[test]\nfn b() { panic!(\"b\") }\n#[test]\nfn c() {}\n",
    )]);
    let run = run(package.path(), &["-j", "1", "--fail-fast"]);
    assert_eq!(run.code, Some(4), "{run:#?}");
    assert_eq!(run.cases(), [("a", "passed"), ("b", "failed")]);
    assert_eq!(run.only("test.plan")["tests"], 3);
}

/// `--unit` takes the tests inside the library and the programs, `--integration` those in `tests/`,
/// each where cargo runs it, under the variables cargo gives it; a workspace's are told with their
/// package.
#[test]
fn a_scope_takes_its_own_tests_where_cargo_runs_them() {
    let member = |name: &str| {
        format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n")
    };
    let is_at_home = "let home = std::env::var_os(\"CARGO_MANIFEST_DIR\").expect(\"cargo's\");\n    \
                      assert_eq!(std::env::current_dir().expect(\"one\"), std::path::Path::new(&home));";
    let (one, two) = (member("one"), member("two"));
    let unit = format!("#[test]\nfn unit() {{\n    {is_at_home}\n}}\n");
    let integration = format!("#[test]\nfn integration() {{\n    {is_at_home}\n}}\n");
    let program = "fn main() {}\n\n#[test]\nfn program() {}\n";
    let package = package(&[
        (
            "Cargo.toml",
            "[workspace]\nmembers = [\"one\", \"two\"]\nresolver = \"3\"\n",
        ),
        ("one/Cargo.toml", &one),
        ("one/src/lib.rs", &unit),
        ("one/tests/all.rs", &integration),
        ("two/Cargo.toml", &two),
        ("two/src/main.rs", program),
        ("two/tests/all.rs", &integration),
    ]);
    for (args, expected) in [
        (&["--unit"][..], &["one unit", "two program"][..]),
        (&["--integration"], &["one integration", "two integration"]),
        (
            &[],
            &[
                "one integration",
                "one unit",
                "two integration",
                "two program",
            ],
        ),
    ] {
        let run = run(package.path(), args);
        assert_eq!(run.code, Some(0), "{args:?}: {run:#?}");
        let mut told: Vec<String> = run
            .events("test.case")
            .into_iter()
            .map(|case| format!("{} {}", text(&case["package"]), text(&case["name"])))
            .collect();
        told.sort_unstable();
        assert_eq!(told, expected, "{args:?}");
    }
}

/// A filter that leaves every test out fails, so a misspelt name is not a pass; a project without
/// tests passes.
#[test]
fn a_filter_that_matches_no_test_fails() {
    let package = package(&[("src/lib.rs", "#[test]\nfn passes() {}\n")]);
    let run_all = run(package.path(), &["pases"]);
    assert_eq!(run_all.code, Some(4), "{run_all:#?}");
    assert_eq!(
        run_all.only("error")["message"],
        "no test matches `pases`; the project has 1"
    );
    assert_eq!(run(package.path(), &["passes"]).code, Some(0));
    // Of the parts of a run the first hears of every test, documentation examples included.
    for (part, code) in [("1/2", 4), ("2/2", 0)] {
        let run = run(package.path(), &["pases", "--shard", part]);
        assert_eq!(run.code, Some(code), "{part}: {run:#?}");
    }
    std::fs::write(package.path().join("src/lib.rs"), "").expect("a library");
    assert_eq!(run(package.path(), &[]).code, Some(0));
}

/// What a passed test printed is shown when the harness is told to show it, and only then.
#[test]
fn a_passed_tests_output_is_shown_when_asked() {
    let package = package(&[(
        "src/lib.rs",
        "#[test]\nfn passes() {\n    println!(\"from a passed test\");\n}\n",
    )]);
    for (args, is_shown) in [(&[][..], false), (&["--", "--show-output"], true)] {
        let output = cargo_bin_cmd!("flui")
            .current_dir(package.path())
            .arg("test")
            .args(args)
            .output()
            .expect("flui runs");
        assert!(output.status.success(), "{args:?}: {output:?}");
        let said = String::from_utf8_lossy(&output.stderr);
        assert_eq!(
            said.contains("from a passed test"),
            is_shown,
            "{args:?}: {said}"
        );
    }
}

/// Tests run side by side, as many as asked: two that wait for each other both pass.
#[test]
fn tests_run_side_by_side() {
    let waits_for = |test: &str, other: &str| {
        format!(
            r#"
#[test]
fn {test}() {{
    std::fs::write("{test}", "").expect("a file");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while !std::path::Path::new("{other}").exists() {{
        assert!(std::time::Instant::now() < deadline, "{other} did not start");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }}
}}
"#
        )
    };
    let package = package(&[(
        "src/lib.rs",
        &(waits_for("one", "other") + &waits_for("other", "one")),
    )]);
    let run = run(package.path(), &["-j", "2"]);
    assert_eq!(run.code, Some(0), "{run:#?}");
    assert_eq!(run.cases().len(), 2, "{run:#?}");
}

/// How many run at once is the run's own option, then the harness's, then its variable, which
/// cargo's configuration may set; one where the tests write to the terminal.
#[test]
fn how_many_run_at_once_is_said_in_one_of_three_places() {
    let package = package(&[("src/lib.rs", "#[test]\nfn passes() {}\n")]);
    let threads = [("RUST_TEST_THREADS", "3")];
    for (args, at_once) in [
        (&["-j", "5", "--", "--test-threads=4"][..], 5),
        (&["--", "--test-threads", "4"], 4),
        (&[], 3),
        (&["-j", "5", "--", "--nocapture"], 1),
    ] {
        let run = run_with(package.path(), args, &threads);
        assert_eq!(run.code, Some(0), "{args:?}: {run:#?}");
        assert_eq!(run.only("test.plan")["at_once"], at_once, "{args:?}");
    }
    std::fs::create_dir(package.path().join(".cargo")).expect("a directory");
    let config = package.path().join(".cargo/config.toml");
    std::fs::write(config, "[env]\nRUST_TEST_THREADS = \"2\"\n").expect("a file");
    assert_eq!(run(package.path(), &[]).only("test.plan")["at_once"], 2);
}

/// The harness's flags that choose tests choose among them; a flag that names no test and leaves
/// every one out is not a misspelt name.
#[test]
fn the_harness_chooses_tests_by_its_own_flags() {
    let package = package(&[(
        "src/lib.rs",
        "#[test]\nfn one() {}\n#[test]\nfn one_more() {}\n\
         #[test]\n#[ignore = \"slow\"]\nfn rare() {}\n",
    )]);
    for (args, cases) in [
        (
            &[][..],
            &[
                ("one", "passed"),
                ("one_more", "passed"),
                ("rare", "ignored"),
            ][..],
        ),
        (&["one", "--", "--exact"], &[("one", "passed")]),
        (
            &["--", "--skip", "more", "--ignored"],
            &[("rare", "passed")],
        ),
        (&["--", "--ignored", "--skip=rare"], &[]),
    ] {
        let run = run(package.path(), args);
        assert_eq!(run.code, Some(0), "{args:?}: {run:#?}");
        let mut told = run.cases();
        told.sort_unstable();
        assert_eq!(told, cases, "{args:?}");
        for case in run.events("test.case") {
            let reason = (case["outcome"] == "ignored").then_some("slow");
            assert_eq!(case["reason"].as_str(), reason, "{args:?}");
        }
    }
    // Its list and its help are its own, and what it would refuse is refused.
    for (json, asked, code, answer) in [
        (&[][..], &["--list"][..], 0, "one_more: test"),
        (&["--json"], &["--list"], 2, ""),
        (&[], &["--help"], 0, "--include-ignored"),
        (&[], &["--skip"], 2, ""),
        (&[], &["--test-threads=0"], 2, ""),
    ] {
        let output = cargo_bin_cmd!("flui")
            .current_dir(package.path())
            .args(json)
            .args(["test", "--"])
            .args(asked)
            .output()
            .expect("flui runs");
        assert_eq!(output.status.code(), Some(code), "{asked:?}: {output:?}");
        let said = String::from_utf8_lossy(&output.stdout);
        assert!(said.contains(answer), "{asked:?}: {said}");
    }
}

/// Under `--failed` a filter chooses among the tests that failed, documentation examples included.
#[test]
fn a_filter_chooses_among_the_failed_tests() {
    let example = |name: &str| format!("/// ```\n/// panic!();\n/// ```\npub fn {name}() {{}}\n");
    let fails = |name: &str| format!("#[test]\nfn {name}() {{ panic!() }}\n");
    let package = package(&[(
        "src/lib.rs",
        &[
            example("red_item"),
            example("blue_item"),
            fails("red"),
            fails("blue"),
        ]
        .concat(),
    )]);
    assert_eq!(run(package.path(), &[]).cases().len(), 4);
    let red = run(package.path(), &["red", "--failed"]);
    let told = red.cases();
    assert_eq!(told.len(), 2, "{red:#?}");
    assert!(
        told.iter().all(|(name, _)| name.contains("red")),
        "{told:?}"
    );
    // The run of some forgets none of the others.
    assert_eq!(run(package.path(), &["--failed"]).cases().len(), 4);
}

/// A documentation example that failed is the same one after an edit above it, and is forgotten
/// once a run of them all does not find it.
#[test]
fn a_failed_example_is_known_by_its_item() {
    let example =
        |above: &str| format!("{above}/// ```\n/// panic!();\n/// ```\npub fn item() {{}}\n");
    let package = package(&[("src/lib.rs", &example(""))]);
    let write = |content: &str| {
        std::fs::write(package.path().join("src/lib.rs"), content).expect("a library");
    };
    assert_eq!(run(package.path(), &[]).code, Some(4));
    write(&example("//! A line above.\n\n"));
    let moved = run(package.path(), &["--failed"]);
    assert_eq!(moved.cases().len(), 1, "{moved:#?}");
    write("/// Without an example.\npub fn item() {}\n");
    assert_eq!(run(package.path(), &[]).code, Some(0));
    let gone = run(package.path(), &["--failed"]);
    assert_eq!(gone.code, Some(0), "{gone:#?}");
    assert_eq!(
        gone.events("test.plan").len(),
        0,
        "nothing failed: {gone:#?}"
    );
}

/// A package whose tests start through `runner`, a shell script.
#[cfg(unix)]
fn package_run_through(runner: &str, files: &[(&str, &str)]) -> TempDir {
    use std::os::unix::fs::PermissionsExt as _;

    let package = package(files);
    let write = |path: &str, content: &str| {
        let path = package.path().join(path);
        std::fs::create_dir_all(path.parent().expect("a directory")).expect("its directory");
        std::fs::write(&path, content).expect("a file");
        path
    };
    write(
        ".cargo/config.toml",
        "[target.'cfg(unix)']\nrunner = [\"tools/runner.sh\", \"a word\"]\n",
    );
    let script = write("tools/runner.sh", &format!("#!/bin/sh\n{runner}"));
    std::fs::set_permissions(script, std::fs::Permissions::from_mode(0o755)).expect("its mode");
    package
}

/// The tests start through the runner the project configures, by a file or by cargo's variable,
/// wherever `flui` itself is, and a cargo they start finds what the user gave it.
#[cfg(unix)]
#[test]
fn the_tests_start_through_the_configured_runner() {
    let package = package_run_through(
        "export STARTED_BY=\"$1\"\nshift\nexec \"$@\"\n",
        &[(
            "src/lib.rs",
            r#"#[test]
fn starts_through_it() {
    let given = |name: &str| std::env::var(name).expect("a variable of the run");
    assert_eq!(std::env::var(given("RUNNER_VARIABLE")).unwrap_or_default(), given("GIVEN"));
    assert_eq!(given("STARTED_BY"), given("EXPECTED"));
    assert!(!given("PATH").contains("with a space"));
}
"#,
        )],
    );
    let rustc = std::process::Command::new("rustc").arg("-vV").output();
    let rustc = String::from_utf8(rustc.expect("rustc runs").stdout).expect("its answer");
    let host = rustc
        .lines()
        .find_map(|line| line.strip_prefix("host: "))
        .expect("its host");
    let variable = format!(
        "CARGO_TARGET_{}_RUNNER",
        host.to_uppercase().replace(['-', '.'], "_")
    );
    // Where the user has it, and where its path holds spaces, at which cargo splits a runner.
    let flui = assert_cmd::cargo::cargo_bin!("flui");
    let spaced = package.path().join("with a space").join("flui");
    std::fs::create_dir_all(spaced.parent().expect("a directory")).expect("its directory");
    if std::fs::hard_link(flui, &spaced).is_err() {
        std::fs::copy(flui, &spaced).expect("a copy of flui");
    }
    for (configured, given, expected) in [
        ("[\"tools/runner.sh\", \"a word\"]", "", "a word"),
        ("\"tools/runner.sh word\"", "", "word"),
        ("\"tools/runner.sh word\"", "tools/runner.sh given", "given"),
    ] {
        let config = format!("[target.'cfg(unix)']\nrunner = {configured}\n");
        std::fs::write(package.path().join(".cargo/config.toml"), config).expect("a file");
        for flui in [flui, &spaced] {
            let mut command = std::process::Command::new(flui);
            command
                .current_dir(package.path())
                .arg("test")
                .env_remove(&variable)
                .envs([
                    ("RUNNER_VARIABLE", variable.as_str()),
                    ("GIVEN", given),
                    ("EXPECTED", expected),
                ]);
            if !given.is_empty() {
                command.env(&variable, given);
            }
            let output = command.output().expect("flui runs");
            let said = String::from_utf8_lossy(&output.stderr);
            assert!(output.status.success(), "{configured}, {given:?}: {said}");
        }
    }
}

/// A program that does not list its tests fails the run, which `--fail-fast` ends there; once it
/// lists them, `--failed` runs them all, since none has run.
#[cfg(unix)]
#[test]
fn a_program_that_does_not_list_its_tests_is_a_failure() {
    let package = package_run_through(
        "shift\ncase \"$*\" in\n*/mute-*--list*)\n    [ -e speaks ] || { echo cannot >&2; exit 7; }\n    ;;\nesac\nexec \"$@\"\n",
        &[
            (
                "tests/mute.rs",
                "#[test]\nfn one() {}\n#[test]\nfn other() {}\n",
            ),
            ("tests/plain.rs", "#[test]\nfn plain() {}\n"),
        ],
    );
    let all = run(package.path(), &[]);
    assert_eq!(all.code, Some(4), "{all:#?}");
    assert_eq!(all.cases(), [("mute", "failed"), ("plain", "passed")]);
    let why = all.failure("mute");
    assert!(
        why.contains("does not list its tests") && why.contains("cannot"),
        "{why}"
    );

    let first = run(package.path(), &["--fail-fast"]);
    assert_eq!(first.code, Some(4), "{first:#?}");
    assert_eq!(first.cases(), [("mute", "failed")]);

    std::fs::write(package.path().join("speaks"), "").expect("a file");
    // A run of some of its tests leaves the others to run.
    let part = run(package.path(), &["--shard", "1/2", "-j", "1"]);
    assert_eq!(part.cases(), [("one", "passed"), ("plain", "passed")]);
    let rest = run(package.path(), &["--failed"]);
    assert_eq!(rest.code, Some(0), "{rest:#?}");
    assert_eq!(rest.cases(), [("other", "passed")]);
}

/// Ctrl-C ends a run that builds or lists its tests, which is no failure of theirs.
#[cfg(unix)]
#[test]
fn a_run_is_interrupted_before_its_tests_start() {
    use std::os::unix::process::CommandExt as _;

    let waits = "echo $$ > waits.pid\nexec sleep 120\n";
    let building = package(&[
        (
            "build.rs",
            r#"fn main() {
    std::fs::write("waits.pid", std::process::id().to_string()).expect("its id");
    std::thread::sleep(std::time::Duration::from_secs(120));
}
"#,
        ),
        ("src/lib.rs", "#[test]\nfn passes() {}\n"),
    ]);
    let listing = package_run_through(waits, &[("src/lib.rs", "#[test]\nfn passes() {}\n")]);
    for (package, during) in [(building, "a build"), (listing, "a list")] {
        // In a group of its own, as a shell starts it: Ctrl-C reaches the whole group.
        let flui = std::process::Command::new(assert_cmd::cargo::cargo_bin!("flui"))
            .current_dir(package.path())
            .args(["--json", "test"])
            .process_group(0)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("flui runs");
        let pid_file = package.path().join("waits.pid");
        let deadline = Instant::now() + Duration::from_secs(60);
        while std::fs::read_to_string(&pid_file).map_or(true, |id| id.trim().is_empty()) {
            assert!(Instant::now() < deadline, "{during} did not start");
            std::thread::sleep(Duration::from_millis(10));
        }
        let status = std::process::Command::new("kill")
            .args(["-INT", "--", &format!("-{}", flui.id())])
            .status()
            .expect("kill runs");
        assert!(status.success());
        let output = flui.wait_with_output().expect("flui ends");
        let said = String::from_utf8_lossy(&output.stdout);
        assert_eq!(output.status.code(), Some(130), "{during}: {said}");
        assert!(!said.contains("test.case"), "{during}: {said}");
        assert_ends(&pid_file);
    }
}

/// A test whose process ended has ended, whatever it left behind goes on writing.
#[cfg(unix)]
#[test]
fn a_process_a_test_left_behind_does_not_hold_it() {
    let package = package(&[(
        "src/lib.rs",
        r#"#[test]
fn leaves_a_process() {
    std::process::Command::new("sh")
        .args(["-c", "while echo noise; do :; done"])
        .spawn()
        .expect("a process");
}
"#,
    )]);
    let run = run(package.path(), &["--timeout", "60"]);
    assert_eq!(run.code, Some(0), "{run:#?}");
    assert_eq!(run.cases(), [("leaves_a_process", "passed")]);
}

/// A documentation example that fails fails the run, whatever form its report was asked in, and is
/// remembered where the report names it.
#[test]
fn a_failed_example_fails_the_run_in_every_form_of_report() {
    let package = package(&[(
        "src/lib.rs",
        "/// ```\n/// println!(\"from one that passes\");\n/// ```\npub fn passes() {}\n\n\
         /// ```\n/// print!(\"no line of its own \");\n/// panic!();\n/// ```\npub fn fails() {}\n",
    )]);
    let quiet = [("CARGO_TERM_QUIET", "true")];
    for (args, envs) in [
        (&[][..], &quiet[..]),
        (&["--", "-q"], &[]),
        (&["--", "--format", "terse"], &[]),
        (&["--", "--show-output"], &[]),
    ] {
        let run = run_with(package.path(), args, envs);
        assert_eq!(run.code, Some(4), "{args:?}: {run:#?}");
        let done = run.only("test.done");
        assert_eq!((&done["passed"], &done["failed"]), (&1.into(), &1.into()));
        assert_eq!(run.events("test.failure").len(), 1, "{args:?}: {run:#?}");
        let again = run_with(package.path(), &["--failed"], &[]);
        assert_eq!(again.cases().len(), 1, "{args:?}: {again:#?}");
        assert_eq!(again.code, Some(4), "{args:?}");
    }
    let mixed = run(package.path(), &["--", "--nocapture"]);
    assert_eq!(mixed.code, Some(4), "{mixed:#?}");
}

/// The members of a workspace remember their failed examples side by side, and `--fail-fast` starts
/// no member's examples after another's failed.
#[test]
fn an_example_is_remembered_in_its_own_crate() {
    let member = |name: &str| {
        format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n")
    };
    let example =
        |item: &str, code: &str| format!("/// ```\n/// {code};\n/// ```\npub fn {item}() {{}}\n");
    let package = package(&[
        (
            "Cargo.toml",
            "[workspace]\nmembers = [\"a\", \"b\"]\nresolver = \"3\"\n",
        ),
        ("a/Cargo.toml", &member("a")),
        ("a/src/lib.rs", &example("fails", "panic!()")),
        ("b/Cargo.toml", &member("b")),
        ("b/src/lib.rs", &example("passes", "b::passes()")),
    ]);
    let first = run(package.path(), &["--fail-fast"]);
    assert_eq!(first.cases().len(), 1, "{first:#?}");
    assert_eq!(run(package.path(), &[]).cases().len(), 2);
    let other = run(&package.path().join("b"), &[]);
    assert_eq!(
        (other.code, other.cases().len()),
        (Some(0), 1),
        "{other:#?}"
    );
    let failed = run(package.path(), &["--failed"]);
    assert_eq!(failed.code, Some(4), "{failed:#?}");
    let case = failed.only("test.case");
    assert_eq!(case["target"], "doc-tests a", "{case}");
}

/// What is remembered as failed follows what became of the test: one its attribute ignores runs
/// again under `--failed` until a run leaves it out, and one that is no more is forgotten.
#[test]
fn a_remembered_failure_ends_with_its_test() {
    let package = package(&[(
        "src/lib.rs",
        "#[test]\n#[ignore]\nfn rare() { panic!() }\n#[test]\nfn passes() {}\n",
    )]);
    assert_eq!(run(package.path(), &["--", "--ignored"]).code, Some(4));
    let again = run(package.path(), &["--failed"]);
    assert_eq!(again.cases(), [("rare", "failed")], "{again:#?}");
    assert_eq!(run(package.path(), &[]).code, Some(0));
    assert_eq!(run(package.path(), &["--failed"]).cases(), []);

    let write = |content: &str| {
        std::fs::write(package.path().join("src/lib.rs"), content).expect("a library");
    };
    write("#[test]\nfn gone() { panic!() }\n#[test]\nfn passes() {}\n");
    assert_eq!(run(package.path(), &[]).code, Some(4));
    write("#[test]\nfn passes() {}\n");
    assert_eq!(run(package.path(), &[]).code, Some(0));
    assert_eq!(run(package.path(), &["--failed"]).cases(), []);
}

/// A program with `harness = false` runs whole with the arguments after `--` as they stand, again
/// where it is to be retried, and has no limit.
#[test]
fn a_program_without_the_harness_runs_whole() {
    let package = package(&[
        (
            "Cargo.toml",
            "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n\
             [[test]]\nname = \"own\"\nharness = false\n\n[workspace]\n",
        ),
        (
            "tests/own.rs",
            r#"fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    assert_eq!(args, ["--format", "its own", "-q"]);
    std::thread::sleep(std::time::Duration::from_secs(2));
    let ran = std::fs::read_to_string("ran").unwrap_or_default() + ".";
    std::fs::write("ran", &ran).expect("a file");
    assert_eq!(ran.len(), 2, "the first try fails");
}
"#,
        ),
    ]);
    let args = [
        "--timeout",
        "1",
        "--retries",
        "1",
        "--",
        "--format",
        "its own",
        "-q",
    ];
    let run = run(package.path(), &args);
    assert_eq!(run.code, Some(0), "{run:#?}");
    let case = run.only("test.case");
    assert_eq!(
        (&case["name"], &case["attempts"]),
        (&"own".into(), &2.into())
    );
}

/// Tests built for another target run whole, as cargo runs them: they are told, a failure of theirs
/// fails the run, and what chooses among tests `flui` starts itself is refused.
///
/// A `rustc` that says it is of another machine makes this one the other target.
#[cfg(unix)]
#[test]
fn the_tests_of_another_target_run_as_cargo_runs_them() {
    use std::os::unix::fs::PermissionsExt as _;

    let rustc = std::process::Command::new("rustc").arg("-vV").output();
    let rustc = String::from_utf8(rustc.expect("rustc runs").stdout).expect("its answer");
    let host = rustc
        .lines()
        .find_map(|line| line.strip_prefix("host: "))
        .expect("its host");
    let package = package(&[
        (
            "src/lib.rs",
            "#[test]\nfn passes() {}\n\
             #[test]\nfn fails() { assert!(std::env::var_os(\"MENDED\").is_some()) }\n",
        ),
        (
            "rustc.sh",
            "#!/bin/sh\nif [ \"$*\" = -vV ]; then\n    \
             rustc -vV | sed 's/^host: .*/host: riscv64gc-unknown-linux-musl/'\nelse\n    \
             exec rustc \"$@\"\nfi\n",
        ),
    ]);
    let wrapper = package.path().join("rustc.sh");
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).expect("its mode");
    let wrapper = wrapper.to_str().expect("a path in Unicode");
    let elsewhere = [("RUSTC", wrapper), ("CARGO_BUILD_TARGET", host)];
    let mended = [elsewhere[0], elsewhere[1], ("MENDED", "1")];

    let all = run_with(package.path(), &["--unit"], &elsewhere);
    assert_eq!(all.code, Some(4), "{all:#?}");
    let mut cases = all.cases();
    cases.sort_unstable();
    assert_eq!(cases, [("fails", "failed"), ("passes", "passed")]);
    assert_eq!(
        all.only("test.plan")["tests"],
        0,
        "none is run by flui itself"
    );
    // Nothing says that it failed, and it cannot be run alone.
    for args in [["--unit", "--failed"], ["--unit", "--shard=1/2"]] {
        let refused = run_with(package.path(), &args, &elsewhere);
        assert_eq!(refused.code, Some(2), "{args:?}: {refused:#?}");
    }
    let passing = run_with(package.path(), &["--unit", "pass"], &elsewhere);
    assert_eq!(passing.cases(), [("passes", "passed")], "{passing:#?}");
    assert_eq!(run_with(package.path(), &[], &mended).code, Some(0));
    let none = run(package.path(), &["--failed"]);
    assert_eq!((none.code, none.cases().len()), (Some(0), 0), "{none:#?}");
}
