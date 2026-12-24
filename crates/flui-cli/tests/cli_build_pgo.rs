//! `flui build --pgo`: the application learns from its tests how it runs.
//!
//! The scenarios that build run in the group `nested-cargo`: they need the component `llvm-tools` of
//! the toolchain, which only that job installs.

use std::path::Path;

use assert_cmd::cargo::cargo_bin_cmd;
use serde_json::Value;
use tempfile::TempDir;

/// The framework, with a feature the kit for tests turns on and the application does not.
const FRAMEWORK: &str = r#"#[inline(never)]
pub fn used(count: u64) -> u64 {
    (0..count).filter(|number| number % 7 != 0).fold(1, u64::wrapping_mul)
}

#[inline(never)]
pub fn left(count: u64) -> u64 {
    (0..count).filter(|number| number % 5 != 0).fold(3, u64::wrapping_mul)
}

#[cfg(not(feature = "release-max-level-info"))]
compile_error!("the application is not built for release");

#[cfg(feature = "testing")]
pub fn tested() {}
"#;

const LIBRARY: &str = "pub fn opened(count: u64) -> u64 {\n    flui::used(count)\n}\n";

const PROGRAM: &str = r#"fn main() {
    let count = std::env::args().count() as u64;
    println!("{}", app::opened(count) + flui::left(count));
}
"#;

const TESTS: &str = r#"#[test]
fn it_opens() {
    kit::pump();
    assert_ne!(app::opened(5000), 1);
    for name in ["RUSTC_WRAPPER", "FLUI_NAMING_THROUGH"] {
        assert_eq!(std::env::var_os(name), None, "{name}");
    }
}
"#;

/// An application of `flui` whose tests are `tests`, in the directory `app` of what is returned.
fn application(tests: &str) -> TempDir {
    let root = TempDir::new().expect("a scratch directory");
    let package = |name: &str, more: &str| {
        format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n{more}")
    };
    let framework = package(
        "flui",
        "[features]\ntesting = []\nrelease-max-level-info = []\n",
    );
    let kit = package(
        "kit",
        "[dependencies]\nflui = { path = \"../framework\", features = [\"testing\"] }\n",
    );
    let app = package(
        "app",
        "[dependencies]\nflui = { path = \"../framework\" }\n\
         [dev-dependencies]\nkit = { path = \"../kit\" }\n[workspace]\n",
    );
    for (path, content) in [
        ("framework/Cargo.toml", framework.as_str()),
        ("framework/src/lib.rs", FRAMEWORK),
        ("kit/Cargo.toml", &kit),
        (
            "kit/src/lib.rs",
            "pub fn pump() {\n    flui::tested();\n}\n",
        ),
        ("app/Cargo.toml", &app),
        // A compiler of the user's own is still the one that compiles.
        (
            "app/.cargo/config.toml",
            if cfg!(unix) {
                "build.rustc-wrapper = \"env\"\n"
            } else {
                ""
            },
        ),
        ("app/src/lib.rs", LIBRARY),
        ("app/src/main.rs", PROGRAM),
        ("app/tests/it.rs", tests),
    ] {
        let path = root.path().join(path);
        std::fs::create_dir_all(path.parent().expect("a directory")).expect("its directory");
        std::fs::write(path, content).expect("a file");
    }
    root
}

#[derive(Debug)]
struct Built {
    code: Option<i32>,
    events: Vec<Value>,
    stderr: String,
}

impl Built {
    fn phases(&self) -> Vec<&str> {
        self.events
            .iter()
            .filter(|event| event["event"] == "build.phase")
            .map(|event| event["name"].as_str().expect("a name"))
            .collect()
    }

    /// Whether the compiler said that the profile holds nothing of `function`, a function of the
    /// framework, as it built the application.
    fn knows_nothing_of(&self, function: &str) -> bool {
        // The end of its symbol: the length of each name and the name.
        let symbol = format!("4flui{}{function} ", function.len());
        self.stderr
            .lines()
            .any(|line| line.contains("no profile data available") && line.contains(&symbol))
    }
}

/// `flui --json build` with `args` in the directory `app` of `root`, whose compiler tells of each
/// function it finds nothing about in a profile.
fn build(root: &Path, args: &[&str]) -> Built {
    let output = cargo_bin_cmd!("flui")
        .current_dir(root.join("app"))
        .args(["--json", "build"])
        .args(args)
        .env("CARGO_NET_OFFLINE", "true")
        .env("CARGO_TARGET_DIR", root.join("target"))
        .env("CARGO_TERM_COLOR", "never")
        .env("RUSTFLAGS", "-Cllvm-args=-pgo-warn-missing-function")
        .output()
        .expect("flui runs");
    Built {
        code: output.status.code(),
        events: String::from_utf8_lossy(&output.stdout)
            .lines()
            .map(|line| serde_json::from_str(line).unwrap_or_else(|_| panic!("an event: {line}")))
            .collect(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    }
}

/// The functions of the framework that the tests ran are those of the application, though the tests
/// link the framework with a feature more; and a build without `--pgo` is as it was before.
#[test]
fn trained_is_what_the_application_shares_with_its_tests() {
    let root = application(TESTS);
    let args = ["desktop", "--release", "--pgo"];
    let built = build(root.path(), &args);
    assert_eq!(built.code, Some(0), "{built:#?}");
    let phases = ["train", "validate", "build_rust", "build_platform"];
    assert_eq!(built.phases(), phases);
    assert!(!built.knows_nothing_of("used"), "{built:#?}");
    // The compiler does tell of a function the tests did not run.
    assert!(built.knows_nothing_of("left"), "{built:#?}");

    let done = built.events.last().expect("an event");
    let artifact = done["artifacts"][0]["path"].as_str().expect("a path");
    let printed = std::process::Command::new(artifact).output();
    assert!(printed.expect("the application starts").status.success());

    let profiles = || {
        let directory = std::fs::read_dir(root.path().join("target/flui-pgo"));
        let names = directory
            .expect("the directory of the two builds")
            .map(|entry| entry.expect("an entry").path());
        let is_profile = |name: &std::path::PathBuf| name.extension() == Some("profdata".as_ref());
        names.filter(is_profile).collect::<Vec<_>>()
    };
    let first = profiles();
    assert_eq!(first.len(), 1, "{first:?}");

    // Other tests teach something else, and what they taught before is gone.
    let more = "#[test]\nfn it_does_both() {\n    kit::pump();\n    \
                assert_ne!(app::opened(9), flui::left(9));\n}\n";
    std::fs::write(root.path().join("app/tests/it.rs"), more).expect("a file");
    let built = build(root.path(), &args);
    assert_eq!(built.code, Some(0), "{built:#?}");
    assert!(!built.knows_nothing_of("used"), "{built:#?}");
    assert!(!built.knows_nothing_of("left"), "{built:#?}");
    let second = profiles();
    assert_eq!(second.len(), 1, "{second:?}");
    assert_ne!(first, second);

    let plain = build(root.path(), &["desktop", "--release"]);
    assert_eq!(plain.code, Some(0), "{plain:#?}");
    assert_eq!(plain.phases(), phases[1..]);
}

/// Nothing is built by the counts of tests that fail, or of none.
#[test]
fn trained_is_nothing_where_the_tests_teach_nothing() {
    for (tests, code, said) in [
        (
            "#[test]\nfn it_fails() {\n    panic!(\"as it should\");\n}\n",
            4,
            "tests failed",
        ),
        ("", 1, "add one that opens a screen"),
    ] {
        let root = application(tests);
        let built = build(root.path(), &["desktop", "--release", "--pgo"]);
        assert_eq!(built.code, Some(code), "{built:#?}");
        assert_eq!(built.phases(), ["train"], "{built:#?}");
        let told = built
            .events
            .iter()
            .any(|event| event.to_string().contains(said));
        assert!(told, "{said}: {built:#?}");
    }
}

#[test]
fn a_build_that_cannot_learn_is_refused_before_it_starts() {
    let root = application(TESTS);
    let elsewhere = if cfg!(windows) { "linux" } else { "windows" };
    for (args, said) in [
        (&["desktop", "--pgo"][..], "--release"),
        (&["android", "--release", "--pgo"], "flui build desktop"),
        (&["web", "--release", "--pgo"], "flui build desktop"),
        (
            &["macos", "--release", "--pgo", "--universal"],
            "--universal",
        ),
        (&["macos", "--release", "--pgo", "--dry-run"], "--dry-run"),
        (
            &[elsewhere, "--release", "--pgo"],
            "tests, which run on this machine",
        ),
    ] {
        let built = build(root.path(), args);
        assert_eq!(built.code, Some(2), "{built:#?}");
        let told = format!("{:?}{}", built.events, built.stderr);
        assert!(told.contains(said), "{said}: {told}");
        assert_eq!(built.phases().len(), 0, "{built:#?}");
    }
    assert!(!root.path().join("target").exists());
}
