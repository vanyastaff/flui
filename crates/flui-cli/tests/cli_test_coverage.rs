//! `flui test --coverage` tells which lines of an app its tests did not run.
//!
//! The scenarios that count run in the group `nested-cargo`: they need the component `llvm-tools` of
//! the toolchain, which only that job installs.

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::{Value, json};
use tempfile::TempDir;

#[cfg(unix)]
use super::cli_test_processes::run_with;
use super::cli_test_processes::{Run, package, run, text};

/// It declares and holds no line of its own.
const LIBRARY: &str = r#"pub mod never;
pub mod price;

pub use stock::left;

include!(concat!(env!("OUT_DIR"), "/made.rs"));

#[cfg(test)]
mod checks;

#[cfg(test)]
#[path = "../shared/aside.rs"]
mod aside;
"#;

const PRICE: &str = r#"pub fn price(count: u32) -> u32 {
    if count > 10 {
        dep::discount(count)
    } else {
        count * shapes::ten!()
    }
}

/// ```
/// assert_eq!(app::price::unused(), 0);
/// ```
#[inline(never)]
pub fn unused() -> u32 {
    0
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_few() {
        if super::price(2) != 20 {
            panic!("a line of a test that does not run");
        }
    }
}
"#;

const CHECKS: &str = r#"#[test]
fn a_check() {
    of_one(super::price::price(1));
}

fn of_one(price: u32) {
    if price != 10 {
        panic!("a line for tests that does not run");
    }
}
"#;

/// Nothing refers to it but the library, which declares it.
const NEVER: &str = "pub fn shown() -> &'static str {\n    \"to nobody\"\n}\n";

const PROGRAM: &str = "fn main() {\n    println!(\"{}\", app::price::price(3));\n}\n";

/// It writes a source, and asks the compiler something, through the wrapper cargo tells it of.
const BUILD: &str = r#"use std::process::Command;

fn main() {
    let into = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    std::fs::write(into.join("made.rs"), "pub fn made() {}\n").unwrap();
    if let Some(wrapper) = std::env::var_os("RUSTC_WORKSPACE_WRAPPER") {
        let mut asked = Command::new(wrapper);
        asked.arg(std::env::var_os("RUSTC").unwrap()).arg("--out-dir").arg(into);
        asked.args(["--crate-name", "asked", "--crate-type", "lib", "src/never.rs"]);
        assert!(asked.status().unwrap().success());
    }
}
"#;

const TESTS: &str = r#"mod common;

#[test]
fn many() {
    assert_eq!(app::price::price(20), 180);
}

#[test]
fn a_program_a_test_starts() {
    let ran = std::process::Command::new(env!("CARGO_BIN_EXE_app")).output();
    assert!(ran.expect("it starts").status.success());
}

#[test]
fn a_cargo_a_test_starts_is_as_the_users() {
    for name in ["RUSTC_WORKSPACE_WRAPPER", "FLUI_COUNTING_THROUGH"] {
        assert_eq!(std::env::var_os(name), None, "{name}");
    }
}
"#;

const SHAPES: &str = r#"#[proc_macro]
pub fn ten(_: proc_macro::TokenStream) -> proc_macro::TokenStream {
    text().parse().unwrap()
}

fn text() -> &'static str {
    "10"
}

#[test]
fn it_is_ten() {
    assert_eq!(text(), "10");
}
"#;

/// An app that depends on a package outside its workspace and on two in it, with tests in each
/// place a test may be.
fn app(more: &[(&str, &str)]) -> (TempDir, TempDir) {
    let package_of = |name: &str| {
        format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n")
    };
    let dep = package(&[
        ("Cargo.toml", &package_of("dep")),
        (
            "src/lib.rs",
            "pub fn discount(count: u32) -> u32 {\n    count * 9\n}\n",
        ),
    ]);
    let manifest = format!(
        "{}\n[dependencies]\ndep = {{ path = {} }}\nshapes = {{ path = \"shapes\" }}\n\
         stock = {{ path = \"stock\" }}\n\n[workspace]\ndefault-members = [\".\", \"shapes\"]\n\n[profile.release]\nlto = \"fat\"\n",
        package_of("app"),
        json!(dep.path())
    );
    let shapes = format!("{}\n[lib]\nproc-macro = true\n", package_of("shapes"));
    let stock = package_of("stock");
    let files = [
        ("Cargo.toml", manifest.as_str()),
        ("build.rs", BUILD),
        ("shared/aside.rs", "#[expect(dead_code)]\nfn aside() {}\n"),
        ("src/lib.rs", LIBRARY),
        ("src/price.rs", PRICE),
        ("src/never.rs", NEVER),
        ("src/checks.rs", CHECKS),
        ("src/main.rs", PROGRAM),
        ("tests/it.rs", TESTS),
        (
            "tests/common/mod.rs",
            "#[expect(dead_code)]\npub fn unused() {}\n",
        ),
        ("shapes/Cargo.toml", &shapes),
        ("shapes/src/lib.rs", SHAPES),
        ("stock/Cargo.toml", &stock),
        ("stock/src/lib.rs", "pub fn left() -> u32 {\n    0\n}\n"),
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
/// again for it. What an example in the documentation runs is not counted, nor what a procedural
/// macro does in the compiler: its own tests alone count for it.
#[test]
fn counted_are_the_lines_of_the_app_alone() {
    let (app, _dep) = app(&[]);
    let plain = run(app.path(), &[]);
    assert_eq!(plain.code, Some(0), "{plain:#?}");
    assert_eq!(plain.events("test.coverage").len(), 0);
    assert!(plain.stderr.contains("Compiling dep"), "{plain:#?}");

    let expected = [
        ("src/main.rs", vec![], json!([])),
        ("src/never.rs", vec![1, 2, 3], json!([[1, 3]])),
        ("shapes/src/lib.rs", vec![2, 3, 4], json!([[2, 4]])),
        ("src/price.rs", vec![13, 14, 15], json!([[13, 15]])),
        ("stock/src/lib.rs", vec![1, 2, 3], json!([[1, 3]])),
    ];
    let missing = expected
        .clone()
        .map(|(file, _, missed)| (file.to_owned(), missed));
    let zero = expected.map(|(file, lines, _)| (file.to_owned(), lines));
    let (mut missing, zero) = (BTreeMap::from(missing), BTreeMap::from(zero));

    let counted = run(app.path(), &["--coverage"]);
    assert_eq!(counted.code, Some(0), "{counted:#?}");
    assert!(counted.stderr.contains("Compiling app"), "{counted:#?}");
    assert!(!counted.stderr.contains("Compiling dep"), "{counted:#?}");
    assert_eq!(missed(&counted), missing);

    let report = Path::new(text(&counted.only("test.coverage")["report"])).to_path_buf();
    assert_eq!(report.file_name(), Some("lcov.info".as_ref()));
    assert_eq!(at_zero(&report), zero);

    // The tests in `tests/` run the same lines, and a linker takes no module they do not refer to.
    // Nor is there an object to take where the whole program is optimized at its link.
    missing.remove("shapes/src/lib.rs");
    let args = ["--coverage", "--integration", "--release"];
    for args in [&args[..2], &args] {
        assert_eq!(missed(&run(app.path(), args)), missing, "{args:?}");
    }

    // The counts themselves are gone, wherever they were written.
    let beside = report.parent().expect("its directory");
    let kept = std::fs::read_dir(beside).expect("a directory").count();
    assert_eq!(kept, 2, "the report is left, and the link to flui");
    let in_the_package = std::fs::read_dir(app.path()).expect("a directory");
    let names = in_the_package.map(|entry| entry.expect("an entry").file_name());
    let left = names.filter(|name| name.to_string_lossy().contains("profraw"));
    assert_eq!(left.count(), 0, "a program writes no counts where it runs");
}

/// A run that fails says what it covered, of the tests it ran, in the file that is asked for.
#[test]
fn counted_are_the_lines_of_a_run_that_fails() {
    let tests = "#[test]\nfn it_fails() {\n    assert_eq!(app::price::price(20), 0);\n}\n";
    let (app, _dep) = app(&[("tests/it.rs", tests)]);
    let report = app.path().join("reports/app.info");
    let named = format!("--coverage={}", report.display());
    let run = run(app.path(), &["it_fails", &named]);
    assert_eq!(run.code, Some(4), "{run:#?}");
    assert_eq!(run.cases(), [("it_fails", "failed")]);
    assert_eq!(at_zero(&report)["src/price.rs"], [5, 13, 14, 15]);
    assert_eq!(missed(&run)["src/price.rs"], json!([[5, 5], [13, 15]]));
}

/// The project's own wrapper of its compiler goes on being used, and what runs while cargo builds
/// counts nothing, nor does what it compiles itself.
#[cfg(unix)]
#[test]
fn counted_are_the_lines_of_an_app_with_a_compiler_wrapper() {
    let configuration = "[build]\nrustc-workspace-wrapper = \"tools/wrap\"\n";
    let (app, _dep) = app(&[(".cargo/config.toml", configuration)]);
    let tools = app.path().join("tools");
    std::fs::create_dir(&tools).expect("a directory");
    script(
        &tools.join("wrap"),
        "echo \"$@\" >> \"$(dirname \"$0\")/calls\"\nexec \"$@\"",
    );
    let run = run(app.path(), &["--coverage"]);
    assert_eq!(run.code, Some(0), "{run:#?}");
    assert_eq!(missed(&run)["src/price.rs"], json!([[13, 15]]));
    let calls = std::fs::read_to_string(tools.join("calls")).expect("the wrapper ran");
    for (name, counts) in [
        ("app", true),
        ("stock", true),
        ("___", false),
        ("build_script_build", false),
        ("asked", false),
    ] {
        let compiled = calls
            .lines()
            .filter(|call| call.contains(&format!("--crate-name {name} ")));
        let compiled: Vec<bool> = compiled
            .map(|call| call.contains("instrument-coverage"))
            .collect();
        assert!(compiled.contains(&counts), "{name}: {calls}");
        assert!(!compiled.contains(&!counts), "{name}: {calls}");
    }
}

/// Makes `file` a program that a shell runs `lines` for.
#[cfg(unix)]
fn script(file: &Path, lines: &str) {
    use std::os::unix::fs::PermissionsExt as _;

    std::fs::write(file, format!("#!/bin/sh\n{lines}\n")).expect("a script");
    let runs = std::fs::Permissions::from_mode(0o755);
    std::fs::set_permissions(file, runs).expect("a file that runs");
}

/// The tools come with the toolchain, and are asked for before anything is built.
#[cfg(unix)]
#[test]
fn a_toolchain_without_the_tools_is_told_how_to_get_them() {
    let app = package(&[]);
    let rustc = app.path().join("rustc");
    let elsewhere = app.path().display();
    script(
        &rustc,
        &format!("case \"$*\" in *sysroot*) echo {elsewhere};; *) exec rustc \"$@\";; esac"),
    );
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

/// `flui --json test` with `args` in `package`, where LLVM's reader is a script of `lines`.
#[cfg(unix)]
fn run_with_reader(package: &Path, args: &[&str], lines: &str) -> Run {
    let tool = |name: &str, lines: &str| {
        let tool = package.join(name);
        script(&tool, lines);
        tool.to_str().expect("a path in Unicode").to_owned()
    };
    let (merge, export) = (tool("merge", "exit 0"), tool("export", lines));
    let tools = [("LLVM_PROFDATA", &*merge), ("LLVM_COV", &*export)];
    run_with(package, args, &tools)
}

/// What the tests say of the app goes before what became of the report.
#[cfg(unix)]
#[test]
fn a_report_that_fails_hides_no_failed_test() {
    let passes = "#[test]\nfn it_passes() {}\n";
    let fails = "#[test]\nfn it_fails() {\n    panic!();\n}\n";
    for (tests, reader, code) in [
        (passes, "exit 3", 1),
        (fails, "exit 3", 4),
        // Ctrl-C as the counts are read ends the run as it does elsewhere.
        (passes, "kill -INT $PPID\nexec sleep 60", 130),
        (fails, "kill -INT $PPID\nexec sleep 60", 130),
    ] {
        let earlier = "target/flui-coverage/lcov.info";
        let app = package(&[("tests/it.rs", tests), (earlier, "of an earlier run")]);
        let run = run_with_reader(app.path(), &["--coverage"], reader);
        assert_eq!(run.code, Some(code), "{tests}{reader}: {run:#?}");
        assert_eq!(run.events("test.coverage").len(), 0);
        assert!(!app.path().join(earlier).exists(), "the report is gone");
    }
}
