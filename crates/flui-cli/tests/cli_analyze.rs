//! Integration tests for `flui analyze`: its agent-skill lint, which needs no cargo.

use assert_cmd::Command;
use assert_cmd::cargo::cargo_bin_cmd;
use predicates::prelude::*;
use tempfile::TempDir;

/// Get a command for the `flui` binary.
fn flui() -> Command {
    cargo_bin_cmd!("flui")
}

/// A skills directory holding one skill whose `SKILL.md` is `text`.
fn skills(dir: &str, text: &str) -> TempDir {
    let root = TempDir::new().expect("temp dir");
    let skill = root.path().join("skills").join(dir);
    std::fs::create_dir_all(&skill).expect("a skill directory");
    std::fs::write(skill.join("SKILL.md"), text).expect("a SKILL.md");
    root
}

#[test]
fn a_skill_in_the_format_passes() {
    let root = skills(
        "drive-app",
        "---\nname: drive-app\ndescription: Drive the app. Use when asked to click.\n---\n# Drive\n",
    );
    flui()
        .args(["--json", "analyze", "--skills"])
        .arg(root.path())
        .assert()
        .success()
        .stdout(predicate::str::contains(r#""ok":true"#));
}

#[test]
fn a_skill_that_breaks_the_format_fails_with_its_finding() {
    let root = skills("drive-app", "---\nname: Drive\ndescription: d\n---\n");
    flui()
        .args(["--json", "analyze", "--skills"])
        .arg(root.path())
        .assert()
        .failure()
        .stdout(predicate::str::contains("analyze.skill"))
        .stdout(predicate::str::contains("`name: Drive` holds a character"))
        .stdout(predicate::str::contains("SKILL.md\""))
        .stdout(predicate::str::contains(r#""ok":false"#));
}

#[test]
fn the_skill_lint_takes_no_clippy_flag() {
    flui()
        .args(["analyze", "--skills", ".", "--fix"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("cannot be used with"));
}

/// A mistyped path fails: it holds no skill, so it checked nothing.
#[test]
fn a_path_that_holds_no_skill_fails() {
    let root = skills("drive-app", "---\nname: drive-app\ndescription: d\n---\n");
    flui()
        .args(["--json", "analyze", "--skills"])
        .arg(root.path().join("skils"))
        .assert()
        .failure()
        .stdout(predicate::str::contains("does not exist"))
        .stdout(predicate::str::contains(r#""ok":false"#));
}
