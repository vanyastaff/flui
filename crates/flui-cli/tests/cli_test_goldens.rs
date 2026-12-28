//! `flui test` asks the tests that hold goldens what its flags say, and tells what became of the
//! pictures. The tests here answer as `flui_painting::pixels::GoldenRun` does, whose own tests are
//! beside it.

use std::path::Path;

use serde_json::json;

use super::cli_test_processes::{package, run, run_with};

/// A test that holds two frames: `new.png`, which has no picture, and one `kept.png` of its own.
const HOLDS: &str = r#"
use std::io::Write as _;

fn log(outcome: &str, name: &str) {
    let mut log = std::fs::OpenOptions::new()
        .append(true)
        .open(std::env::var_os("FLUI_GOLDENS_LOG").expect("a log"))
        .expect("the log is there");
    let store = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/goldens");
    writeln!(log, "{outcome}\t{store}/{name}.png").expect("a line");
}

#[test]
fn holds() {
    assert_eq!(std::env::var("LP_NUM_THREADS").as_deref(), Ok("1"));
    let width = std::env::var("LP_NATIVE_VECTOR_WIDTH");
    println!("vectors of {width:?}");
    let blesses = std::env::var_os("FLUI_BLESS").is_some();
    let requires = std::env::var_os("FLUI_REQUIRE_GOLDENS").is_some();
    log(if blesses { "unchanged" } else { "matches" }, "kept");
    log(if blesses { "blessed" } else { "unverified" }, "new");
    assert!(!requires, "a frame that is not verified");
}
"#;

fn picture(name: &str) -> String {
    Path::new("tests/goldens").join(name).display().to_string()
}

#[test]
fn a_run_takes_verifies_or_goes_past_its_goldens() {
    let app = package(&[("tests/holds.rs", HOLDS)]);

    let plain = run(app.path(), &[]);
    assert_eq!(plain.code, Some(0), "{plain:#?}");
    let told = plain.only("test.goldens");
    assert_eq!(told["matching"], 1);
    assert_eq!(told["unverified"], json!([picture("new.png")]));

    let required = run(app.path(), &["--goldens"]);
    assert_eq!(required.cases(), [("holds", "failed")]);
    assert_ne!(required.code, Some(0));

    let blessed = run_with(
        app.path(),
        &["--bless"],
        &[("LP_NATIVE_VECTOR_WIDTH", "128")],
    );
    assert_eq!(blessed.code, Some(0), "{blessed:#?}");
    let told = blessed.only("test.goldens");
    assert_eq!(told["blessed"], json!([picture("new.png")]));
    assert_eq!(
        (&told["matching"], &told["differing"]),
        (&json!(1), &json!([]))
    );

    // Of this run alone, and gone with it.
    let left = std::fs::read_dir(app.path().join("target")).expect("cargo's directory");
    let mut left = left.map(|entry| entry.expect("an entry").file_name());
    assert!(!left.any(|name| name.to_string_lossy().starts_with("goldens-")));
}

#[test]
fn a_run_that_was_to_take_goldens_says_that_no_test_holds_one() {
    let app = package(&[("tests/holds.rs", "#[test]\nfn holds_none() {}\n")]);
    let blessed = run(app.path(), &["--bless"]);
    assert_eq!(blessed.code, Some(0));
    assert_eq!(
        blessed.events("test.goldens"),
        [] as [&serde_json::Value; 0]
    );
    let warned = format!("{blessed:?}");
    assert!(warned.contains("No test held a golden"), "{warned}");
    assert!(!format!("{:?}", run(app.path(), &[])).contains("No test held a golden"));
}
