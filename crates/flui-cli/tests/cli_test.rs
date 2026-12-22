//! `flui test` names the capture root a scenario tester writes under (ADR-0406 §2).

use std::path::Path;

use assert_cmd::cargo::cargo_bin_cmd;
use tempfile::TempDir;

/// A package with no dependencies whose one test prints the two capture variables it was run with.
fn package_that_prints_its_capture_variables() -> TempDir {
    let dir = TempDir::new().expect("a scratch directory");
    std::fs::write(
        dir.path().join("Cargo.toml"),
        "[package]\nname = \"captures\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[workspace]\n",
    )
    .expect("a manifest");
    std::fs::create_dir_all(dir.path().join("src")).expect("a source directory");
    std::fs::write(dir.path().join("src/lib.rs"), "").expect("a library");
    std::fs::create_dir_all(dir.path().join("tests")).expect("a tests directory");
    std::fs::write(
        dir.path().join("tests/variables.rs"),
        r#"#[test]
fn prints_the_capture_variables() {
    println!("CAPTURE={:?}", std::env::var_os("FLUI_TEST_CAPTURE"));
    println!("EVERY={:?}", std::env::var_os("FLUI_TEST_CAPTURE_EVERY"));
}
"#,
    )
    .expect("a test");
    dir
}

/// What `flui test` with `args` printed in `package`, run with `capture` as the caller's root.
fn run(package: &Path, args: &[&str], capture: Option<&str>) -> String {
    let mut flui = cargo_bin_cmd!("flui");
    flui.current_dir(package)
        .arg("test")
        .args(args)
        .args(["--", "--nocapture"])
        .env_remove("FLUI_TEST_CAPTURE")
        .env_remove("FLUI_TEST_CAPTURE_EVERY")
        // With one test thread libtest prints `test name ... ` on the line the test writes to.
        .env_remove("RUST_TEST_THREADS");
    if let Some(root) = capture {
        flui.env("FLUI_TEST_CAPTURE", root);
    }
    let output = flui.output().expect("flui runs");
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(
        output.status.success(),
        "flui test {args:?} passes: {stdout}{}",
        String::from_utf8_lossy(&output.stderr)
    );
    stdout
}

/// Each run of a tester writes under a root named for the tree's revision, outside a git work
/// tree `worktree`; `--capture` turns on the capture of every step, and a root the caller set
/// wins.
///
/// Fails if `flui test` leaves the root unset, `--capture` leaves every step off, a plain run turns
/// it on, or the caller's root is replaced.
#[test]
fn flui_test_names_the_capture_root_and_capture_every_step() {
    let package = package_that_prints_its_capture_variables();
    let filter = "prints_the_capture_variables";
    let root = Path::new("flui-captures").join("worktree");
    let root = root.to_str().expect("a UTF-8 path");
    for (args, caller, capture, every) in [
        (&[filter][..], None, root, "None"),
        (&["--capture", filter][..], None, root, "Some(\"1\")"),
        (&[filter][..], Some("/elsewhere"), "/elsewhere", "None"),
    ] {
        let stdout = run(package.path(), args, caller);
        let line = |name: &str| {
            stdout
                .lines()
                .find_map(|line| line.strip_prefix(name))
                .unwrap_or_else(|| panic!("{args:?}: the test printed {name}: {stdout}"))
                .to_owned()
        };
        let printed = line("CAPTURE=");
        let expected_escaped = format!("{capture:?}");
        let expected_suffix = expected_escaped.trim_matches('"');
        assert!(
            printed.starts_with("Some(")
                && printed.trim_end_matches("\")").ends_with(expected_suffix),
            "{args:?} with {caller:?}: the root is {printed}, not one ending in {expected_suffix}"
        );
        assert_eq!(line("EVERY="), every, "{args:?}: the capture of every step");
    }
}

/// `--capture` without a filter is refused before anything runs: a capture of every step of every
/// test costs tens of milliseconds a step on a large tree.
///
/// Fails if `flui test --capture` runs without a filter.
#[test]
fn capture_without_a_filter_is_refused() {
    let package = TempDir::new().expect("a scratch directory");
    cargo_bin_cmd!("flui")
        .current_dir(package.path())
        .args(["test", "--capture"])
        .assert()
        .failure()
        .code(2);
}

/// A package with no dependencies whose library holds `tests`.
fn package_with(name: &str, tests: &str) -> TempDir {
    let dir = TempDir::new().expect("a scratch directory");
    std::fs::write(
        dir.path().join("Cargo.toml"),
        format!(
            "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[workspace]\n"
        ),
    )
    .expect("a manifest");
    std::fs::create_dir_all(dir.path().join("src")).expect("a source directory");
    std::fs::write(dir.path().join("src/lib.rs"), tests).expect("a library");
    dir
}

/// The events of `flui --json test` in `package`, what it wrote to standard error, and its exit
/// code.
fn events(package: &Path) -> (Vec<serde_json::Value>, String, Option<i32>) {
    let output = cargo_bin_cmd!("flui")
        .current_dir(package)
        .args(["--json", "test"])
        .output()
        .expect("flui runs");
    let events = String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(|line| serde_json::from_str(line).unwrap_or_else(|_| panic!("an event: {line}")))
        .collect::<Vec<serde_json::Value>>();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    (events, stderr, output.status.code())
}

/// The events of `kind`.
fn of<'a>(events: &'a [serde_json::Value], kind: &str) -> Vec<&'a serde_json::Value> {
    events
        .iter()
        .filter(|event| event["event"] == kind)
        .collect()
}

/// A program that runs an application's tests learns each one's name, target and end, what a failed
/// one printed, and the counts, over every target; a process a test leaves behind, which holds its
/// output open, does
/// not hold the run.
#[test]
fn a_machine_reader_learns_each_test_and_what_a_failed_one_printed() {
    let left_behind = if cfg!(unix) {
        r#"std::process::Command::new("sleep").arg("30").spawn().expect("a process");"#
    } else {
        ""
    };
    let package = package_with(
        "reported",
        &format!(
            r#"/// ```
/// assert_eq!(reported::one(), 1);
/// ```
pub fn one() -> i32 {{ 1 }}

#[test]
fn passes() {{ {left_behind} }}

#[test]
fn fails() {{
    println!("printed by the test");
    assert_eq!(super::one(), 2, "one is one");
}}

#[test]
#[ignore = "needs a window"]
fn waits() {{}}
"#
        )
        .replace("super::one", "one"),
    );
    let started = std::time::Instant::now();
    let (events, stderr, code) = events(package.path());
    assert!(
        started.elapsed() < std::time::Duration::from_secs(28),
        "the run waited for the process its test left behind"
    );
    assert_eq!(code, Some(4), "{stderr}");
    let (unit, documentation): (Vec<_>, Vec<_>) =
        of(&events, "test.case").into_iter().partition(|case| {
            case["target"] == "unittests src/lib.rs" && case["executable"].is_string()
        });
    let [example] = documentation[..] else {
        panic!("the example runs though a test before it failed: {events:?}");
    };
    assert_eq!(example["target"], "doc-tests reported");
    assert_eq!(example["outcome"], "passed");
    let mut cases: Vec<(&str, &str)> = unit
        .iter()
        .map(|case| {
            (
                case["name"].as_str().expect("a name"),
                case["outcome"].as_str().expect("an outcome"),
            )
        })
        .collect();
    cases.sort_unstable();
    assert_eq!(
        cases,
        [
            ("fails", "failed"),
            ("passes", "passed"),
            ("waits", "ignored")
        ],
        "{stderr}"
    );
    let [failure] = of(&events, "test.failure")[..] else {
        panic!("one failure: {events:?}");
    };
    assert_eq!(failure["name"], "fails");
    let printed = failure["output"].as_str().expect("its output");
    assert!(
        printed.contains("printed by the test") && printed.contains("one is one"),
        "{printed}"
    );
    let [done] = of(&events, "test.done")[..] else {
        panic!("one end: {events:?}");
    };
    for (field, expected) in [("passed", 2), ("failed", 1), ("ignored", 1), ("targets", 2)] {
        assert_eq!(done[field], expected, "{field}: {done}");
    }
    assert_eq!(done["ok"], false);
}

/// A package that does not compile starts no target, and what the compiler said is on standard
/// error.
#[test]
fn a_machine_reader_sees_why_the_tests_did_not_build() {
    let package = package_with("broken", "pub fn one() -> i32 { missing }\n");
    let (events, stderr, code) = events(package.path());
    assert_eq!(code, Some(4), "{stderr}");
    let [done] = of(&events, "test.done")[..] else {
        panic!("one end: {events:?}");
    };
    assert_eq!(done["targets"], 0, "{done}");
    assert!(stderr.contains("cannot find value `missing`"), "{stderr}");
}

#[test]
fn a_machine_reader_learns_that_every_test_passed() {
    let package = package_with("passing", "#[test]\nfn passes() {}\n");
    let (events, stderr, code) = events(package.path());
    assert_eq!(code, Some(0), "{stderr}");
    let [done] = of(&events, "test.done")[..] else {
        panic!("one end: {events:?}");
    };
    assert_eq!(done["ok"], true, "{done}");
    assert_eq!(done["passed"], 1, "{done}");
}

/// A test process that dies amid its report leaves its last failure open, which is told all the
/// same, with what was read of it.
#[test]
fn a_machine_reader_learns_the_failure_a_report_was_cut_short_in() {
    let package = package_with("cut", "");
    let manifest = package.path().join("Cargo.toml");
    let mut written = std::fs::read_to_string(&manifest).expect("a manifest");
    written.push_str("\n[[test]]\nname = \"short\"\nharness = false\n");
    std::fs::write(&manifest, written).expect("the manifest is written again");
    std::fs::create_dir_all(package.path().join("tests")).expect("a test directory");
    std::fs::write(
        package.path().join("tests/short.rs"),
        "fn main() {\n    println!(\"---- one stdout ----\\nthe last line\");\n    \
         std::process::exit(101);\n}\n",
    )
    .expect("a test program");
    let (events, stderr, code) = events(package.path());
    assert_eq!(code, Some(4), "{stderr}");
    let [failure] = of(&events, "test.failure")[..] else {
        panic!("one failure: {events:?}");
    };
    assert_eq!(failure["name"], "one");
    assert!(
        failure["output"]
            .as_str()
            .is_some_and(|output| output.starts_with("the last line")),
        "{failure}"
    );
}
