//! `flui test --coverage` tells which lines of an app its tests did not run.
//!
//! The scenarios that count run in the group `nested-cargo`: they need the component `llvm-tools` of
//! the toolchain, which only that job installs.

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::{Value, json};
use tempfile::TempDir;

use super::cli_test_processes::{Run, package, run, run_with, text};

const LIBRARY: &str = r#"pub mod never;

pub fn price(count: u32) -> u32 {
    if count > 10 {
        dep::discount(count)
    } else {
        count * 10
    }
}

/// ```
/// assert_eq!(app::unused(), 0);
/// ```
#[inline(never)]
pub fn unused() -> u32 {
    0
}

include!(concat!(env!("OUT_DIR"), "/made.rs"));

#[cfg(test)]
mod tests {
    #[test]
    fn a_few() {
        if super::price(2) != 20 {
            panic!("a line of a test that does not run");
        }
    }
}

#[cfg(test)]
mod checks;

#[cfg(test)]
#[path = "../shared/aside.rs"]
mod aside;
"#;

const BUILD: &str = r#"fn main() {
    let made = std::path::Path::new(&std::env::var_os("OUT_DIR").unwrap()).join("made.rs");
    std::fs::write(made, "pub fn made() {}\n").unwrap();
}
"#;

const CHECKS: &str = r#"#[test]
fn a_check() {
    of_one(super::price(1));
}

fn of_one(price: u32) {
    if price != 10 {
        panic!("a line for tests that does not run");
    }
}
"#;

/// Nothing refers to it but the library, which declares it.
const NEVER: &str = "pub fn shown() -> &'static str {\n    \"to nobody\"\n}\n";

const PROGRAM: &str = "fn main() {\n    println!(\"{}\", app::price(3));\n}\n";

const TESTS: &str = r#"mod common;

#[test]
fn many() {
    assert_eq!(app::price(20), 180);
}

#[test]
fn a_program_a_test_starts() {
    let ran = std::process::Command::new(env!("CARGO_BIN_EXE_app")).output();
    assert!(ran.expect("it starts").status.success());
}

#[test]
fn a_cargo_a_test_starts_is_as_the_users() {
    for name in ["RUSTC_WORKSPACE_WRAPPER", "FLUI_TEST_INSTRUMENTED"] {
        assert_eq!(std::env::var_os(name), None, "{name}");
    }
}
"#;

/// An app that depends on a package outside its workspace, with tests in each place a test may be.
fn app(more: &[(&str, &str)]) -> (TempDir, TempDir) {
    let dep = TempDir::new().expect("a scratch directory");
    std::fs::create_dir(dep.path().join("src")).expect("a directory");
    for (file, content) in [
        (
            "Cargo.toml",
            "[package]\nname = \"dep\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
        ),
        (
            "src/lib.rs",
            "pub fn discount(count: u32) -> u32 {\n    count * 9\n}\n",
        ),
    ] {
        std::fs::write(dep.path().join(file), content).expect("a file");
    }
    let manifest = format!(
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n\
         [dependencies]\ndep = {{ path = {:?} }}\n\n[workspace]\n",
        dep.path()
    );
    let files = [
        ("Cargo.toml", manifest.as_str()),
        ("build.rs", BUILD),
        ("shared/aside.rs", "#[expect(dead_code)]\nfn aside() {}\n"),
        ("src/lib.rs", LIBRARY),
        ("src/never.rs", NEVER),
        ("src/checks.rs", CHECKS),
        ("src/main.rs", PROGRAM),
        ("tests/it.rs", TESTS),
        (
            "tests/common/mod.rs",
            "#[expect(dead_code)]\npub fn unused() {}\n",
        ),
    ];
    let files: Vec<_> = files.into_iter().chain(more.iter().copied()).collect();
    (package(&files), dep)
}

/// The lines each file is said to miss, as stretches.
fn missed(run: &Run) -> BTreeMap<String, Value> {
    let told = run.only("test.coverage");
    let files = told["files"].as_array().expect("a list of files").iter();
    files
        .map(|file| {
            (
                text(&file["file"]).replace('\\', "/"),
                file["missed"].clone(),
            )
        })
        .collect()
}

/// The lines each file of the report in `lcov`'s format holds a count of zero for.
fn at_zero(report: &Path) -> BTreeMap<String, Vec<u32>> {
    let report = std::fs::read_to_string(report).expect("the report");
    let mut files: BTreeMap<String, Vec<u32>> = BTreeMap::new();
    let mut file = String::new();
    for line in report.lines() {
        if let Some(name) = line.strip_prefix("SF:") {
            file = name.replace('\\', "/");
        } else if let Some(line) = line.strip_prefix("DA:") {
            let (line, count) = line.split_once(',').expect("a line and its count");
            let zero = files.entry(file.clone()).or_default();
            zero.extend((count == "0").then(|| line.parse::<u32>().expect("a number")));
        }
    }
    files
}

/// Whose lines are told: every file of the app's own, one no test comes near among them, and
/// neither what it depends on nor what is built for tests. What the app depends on is not built
/// again for it. What an example in the documentation runs is not counted.
#[test]
fn counted_are_the_lines_of_the_app_alone() {
    let (app, _dep) = app(&[]);
    let plain = run(app.path(), &[]);
    assert_eq!(plain.code, Some(0), "{plain:#?}");
    assert!(plain.events("test.coverage").is_empty());
    assert!(plain.stderr.contains("Compiling dep"), "{plain:#?}");

    let counted = run(app.path(), &["--coverage"]);
    assert_eq!(counted.code, Some(0), "{counted:#?}");
    assert!(counted.stderr.contains("Compiling app"), "{counted:#?}");
    assert!(!counted.stderr.contains("Compiling dep"), "{counted:#?}");
    let expected = [
        ("src/lib.rs", json!([[15, 17]])),
        ("src/main.rs", json!([])),
        ("src/never.rs", json!([[1, 3]])),
    ];
    let expected = expected.map(|(file, missed)| (file.to_owned(), missed));
    assert_eq!(missed(&counted), BTreeMap::from(expected));

    let report = Path::new(text(&counted.only("test.coverage")["report"])).to_path_buf();
    assert_eq!(report.file_name(), Some("lcov.info".as_ref()));
    let expected = [
        ("src/lib.rs", vec![15, 16, 17]),
        ("src/main.rs", vec![]),
        ("src/never.rs", vec![1, 2, 3]),
    ];
    let expected = expected.map(|(file, lines)| (file.to_owned(), lines));
    assert_eq!(at_zero(&report), BTreeMap::from(expected));

    // The counts themselves are gone, wherever they were written.
    let beside = std::fs::read_dir(report.parent().expect("its directory")).expect("a directory");
    assert_eq!(beside.count(), 1, "the report alone is left");
    let in_the_package = std::fs::read_dir(app.path()).expect("a directory");
    let names = in_the_package.map(|entry| entry.expect("an entry").file_name());
    let left = names.filter(|name| name.to_string_lossy().contains("profraw"));
    assert_eq!(left.count(), 0, "a program writes no counts where it runs");
}

/// A run that fails says what it covered, of the tests it ran, in the file that is asked for.
#[test]
fn counted_are_the_lines_of_a_run_that_fails() {
    let tests = "#[test]\nfn it_fails() {\n    assert_eq!(app::price(20), 0);\n}\n";
    let (app, _dep) = app(&[("tests/it.rs", tests)]);
    let report = app.path().join("reports/app.info");
    let named = format!("--coverage={}", report.display());
    let run = run(app.path(), &["it_fails", &named]);
    assert_eq!(run.cases(), [("it_fails", "failed")]);
    let zero = at_zero(&report);
    assert_eq!(zero["src/lib.rs"], [7, 15, 16, 17], "{run:#?}");
    assert_eq!(missed(&run)["src/lib.rs"], json!([[7, 7], [15, 17]]));
}

/// A report is of the run that was asked for it: with no tests there is none.
#[test]
fn counted_is_nothing_of_tests_that_do_not_build() {
    let (app, _dep) = app(&[("tests/it.rs", "fn main() { nothing_of_the_name() }\n")]);
    let report = app.path().join("app.info");
    std::fs::write(&report, "of an earlier run").expect("a file");
    let run = run(app.path(), &[&format!("--coverage={}", report.display())]);
    assert_ne!(run.code, Some(0));
    assert!(run.events("test.coverage").is_empty(), "{run:#?}");
    assert!(!report.exists(), "the earlier report is gone");
}

/// The project's own wrapper of its compiler goes on being used, and what runs while cargo builds
/// counts nothing.
#[cfg(unix)]
#[test]
fn counted_are_the_lines_of_an_app_with_a_compiler_wrapper() {
    use std::os::unix::fs::PermissionsExt as _;

    let configuration = "[build]\nrustc-workspace-wrapper = \"tools/wrap\"\n";
    let wrapper = "#!/bin/sh\necho \"$@\" >> \"$(dirname \"$0\")/calls\"\nexec \"$@\"\n";
    let (app, _dep) = app(&[
        (".cargo/config.toml", configuration),
        ("tools/wrap", wrapper),
    ]);
    let tools = app.path().join("tools");
    let runs = std::fs::Permissions::from_mode(0o755);
    std::fs::set_permissions(tools.join("wrap"), runs).expect("a file that runs");
    let run = run(app.path(), &["--coverage"]);
    assert_eq!(run.code, Some(0), "{run:#?}");
    assert_eq!(missed(&run)["src/lib.rs"], json!([[15, 17]]));
    let calls = std::fs::read_to_string(tools.join("calls")).expect("the wrapper ran");
    let counts = |name: &str| {
        let compiled = calls.lines().filter(|call| call.contains(name));
        let counts: Vec<bool> = compiled
            .map(|call| call.contains("instrument-coverage"))
            .collect();
        assert!(!counts.is_empty(), "{name}: {calls}");
        counts
    };
    assert!(!counts("--crate-name app ").contains(&false), "{calls}");
    let of_the_build = counts("--crate-name build_script_build ");
    assert!(!of_the_build.contains(&true), "{calls}");
}

/// The tools come with the toolchain, and are asked for before anything is built.
#[cfg(unix)]
#[test]
fn a_toolchain_without_the_tools_is_told_how_to_get_them() {
    use std::os::unix::fs::PermissionsExt as _;

    let app = package(&[]);
    let rustc = app.path().join("rustc");
    let elsewhere = app.path().display();
    let script = format!(
        "#!/bin/sh\ncase \"$*\" in *sysroot*) echo {elsewhere};; *) exec rustc \"$@\";; esac\n"
    );
    std::fs::write(&rustc, script).expect("a script");
    let runs = std::fs::Permissions::from_mode(0o755);
    std::fs::set_permissions(&rustc, runs).expect("a file that runs");
    let rustc = rustc.to_str().expect("a path in Unicode");
    let run = run_with(app.path(), &["--coverage"], &[("RUSTC", rustc)]);
    assert_ne!(run.code, Some(0));
    assert!(
        run.stderr.contains("rustup component add llvm-tools"),
        "{run:#?}"
    );
    assert!(
        !app.path().join("target/debug").exists(),
        "nothing was built"
    );
}
