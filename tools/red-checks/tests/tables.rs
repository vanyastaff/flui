//! A case that a table names is judged by the test that runs the table.

use std::path::Path;
use std::process::Command;

use red_checks::{Site, Sources};

/// A `.txt` file, for in a tracked Rust file its comment would be a break of this package.
const CASES: &str = include_str!("fixtures/recorded.rs.txt");

const GATHERED: &str = "\
mod recorded;

#[test]
fn another() {}

#[test]
fn all_of_them() {
    for (_, case) in contracts() {
        case();
    }
}

fn contracts() -> Vec<(&'static str, fn())> {
    recorded::CASES.to_vec()
}
";

#[test]
fn a_case_belongs_to_the_test_that_names_what_gathers_its_table() {
    let checkout = tempfile::tempdir().expect("a scratch directory");
    let root = checkout.path();
    std::fs::create_dir(root.join("tests")).expect("made");
    for (file, text) in [
        ("Cargo.toml", "[package]\nname = \"cases\"\n"),
        ("tests/it.rs", GATHERED),
        ("tests/recorded.rs", CASES),
        (
            "tests/a.rs",
            "fn counts() {}\n\n#[test]\nfn one() {\n    counts();\n}\n",
        ),
    ] {
        std::fs::write(root.join(file), text).expect("written");
    }
    for args in [&["init", "--quiet"][..], &["add", "."]] {
        let run = Command::new("git").current_dir(root).args(args).status();
        assert!(run.expect("git starts").success(), "git {args:?}");
    }
    let packages = Sources::of_checkout(root).expect("the sources are read");
    let [sources] = packages.as_slice() else {
        panic!("one package: {packages:?}");
    };
    let breaks = sources.breaks().expect("the diff reads");
    let site: &Site = &breaks[0].site;
    assert_eq!(site.file, Path::new("tests/recorded.rs"));
    assert_eq!(sources.test_of(site).as_deref(), Some("all_of_them"));
}
