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
        // On one thread libtest prints a test's name on the line its output starts on.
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
