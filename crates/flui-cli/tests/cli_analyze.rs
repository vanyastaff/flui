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

/// A one-crate project whose library is `library`, with `skills/<dir>/SKILL.md` holding `text` when
/// given: `flui analyze` without `--skills` lints the skills, then runs clippy here.
fn project_with(library: &str, skill: Option<(&str, &str)>) -> TempDir {
    let root = TempDir::new().expect("temp dir");
    std::fs::write(
        root.path().join("Cargo.toml"),
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[workspace]\n",
    )
    .expect("a manifest");
    std::fs::create_dir_all(root.path().join("src")).expect("a source directory");
    std::fs::write(root.path().join("src/lib.rs"), library).expect("a library");
    if let Some((dir, text)) = skill {
        let skill_dir = root.path().join("skills").join(dir);
        std::fs::create_dir_all(&skill_dir).expect("a skill directory");
        std::fs::write(skill_dir.join("SKILL.md"), text).expect("a SKILL.md");
    }
    root
}

/// A one-crate project that clippy accepts, with the skill `skill` when given.
fn project(skill: Option<(&str, &str)>) -> TempDir {
    project_with("", skill)
}

/// A library clippy refuses under `-D warnings`.
const REFUSED_LIBRARY: &str = "pub fn unused() {\n    let value = 1;\n}\n";

/// Clippy runs after a skill finding, and fails the run on its own when the skills are clean.
#[test]
fn clippy_runs_beside_the_skill_lint_and_fails_the_run_alone() {
    let both = project_with(
        REFUSED_LIBRARY,
        Some(("Bad", "---\nname: Bad\ndescription: d\n---\n")),
    );
    flui()
        .current_dir(both.path())
        .arg("analyze")
        .assert()
        .failure()
        .stderr(predicate::str::contains("unused variable"))
        .stderr(predicate::str::contains("holds a character other than"));
    let clippy_alone = project_with(
        REFUSED_LIBRARY,
        Some(("drive-app", "---\nname: drive-app\ndescription: d\n---\n")),
    );
    flui()
        .current_dir(clippy_alone.path())
        .arg("analyze")
        .assert()
        .failure()
        .stderr(predicate::str::contains("unused variable"))
        .stderr(predicate::str::contains("Analysis found issues"))
        .stderr(predicate::str::contains("in the agent skills").not());
}

/// The events a `--json` run wrote to stdout, as `event` names with their `ok`.
fn done_events(stdout: &[u8]) -> Vec<Option<bool>> {
    String::from_utf8_lossy(stdout)
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).expect("an NDJSON line"))
        .filter(|event| event["event"] == "analyze.done")
        .map(|event| event["ok"].as_bool())
        .collect()
}

/// A project whose skills break the format fails after clippy passed, and says so.
#[test]
fn a_project_with_a_bad_skill_fails_though_clippy_passes() {
    let root = project(Some(("Bad", "---\nname: Bad\ndescription: d\n---\n")));
    flui()
        .current_dir(root.path())
        .arg("analyze")
        .assert()
        .failure()
        .stderr(predicate::str::contains(
            "Analysis found issues in the agent skills",
        ))
        .stderr(predicate::str::is_match(r"Checked 1 agent skill\b").expect("a pattern"));
    // From a subdirectory the skills are still the workspace's.
    flui()
        .current_dir(root.path().join("src"))
        .arg("analyze")
        .assert()
        .failure()
        .stderr(predicate::str::contains(
            "Analysis found issues in the agent skills",
        ));
    let json = flui()
        .current_dir(root.path())
        .args(["--json", "analyze"])
        .assert()
        .failure();
    assert_eq!(
        done_events(&json.get_output().stdout),
        [Some(false)],
        "one analyze.done event, not ok"
    );
}

/// A project whose skills are in the format succeeds, counts them and reports `ok`.
#[test]
fn a_project_with_a_good_skill_passes_and_counts_it() {
    let root = project(Some((
        "drive-app",
        "---\nname: drive-app\ndescription: d\n---\n",
    )));
    flui()
        .current_dir(root.path())
        .arg("analyze")
        .assert()
        .success()
        .stderr(predicate::str::is_match(r"Checked 1 agent skill\b").expect("a pattern"))
        .stderr(predicate::str::contains(
            "Analysis complete - no issues found",
        ));
    let json = flui()
        .current_dir(root.path())
        .args(["--json", "analyze"])
        .assert()
        .success();
    assert_eq!(done_events(&json.get_output().stdout), [Some(true)]);
}

/// With no skill the count line is not printed.
#[test]
fn a_project_without_skills_prints_no_count() {
    let root = project(None);
    flui()
        .current_dir(root.path())
        .arg("analyze")
        .assert()
        .success()
        .stderr(predicate::str::contains("Checked").not())
        .stderr(predicate::str::contains(
            "Analysis complete - no issues found",
        ));
}

/// `--skills` narrates its outcome in human mode as it reports it in JSON.
#[test]
fn the_skill_lint_narrates_its_outcome() {
    let good = skills("drive-app", "---\nname: drive-app\ndescription: d\n---\n");
    flui()
        .args(["analyze", "--skills"])
        .arg(good.path())
        .assert()
        .success()
        .stderr(predicate::str::is_match(r"Checked 1 agent skill\b").expect("a pattern"))
        .stderr(predicate::str::contains(
            "Every agent skill is in the format",
        ));
    let bad = skills("drive-app", "---\nname: Drive\ndescription: d\n---\n");
    flui()
        .args(["analyze", "--skills"])
        .arg(bad.path())
        .assert()
        .failure()
        .stderr(predicate::str::contains(
            "Analysis found issues in the agent skills",
        ))
        .stderr(predicate::str::contains("`name: Drive` holds a character"));
    let json = flui()
        .args(["--json", "analyze", "--skills"])
        .arg(good.path())
        .assert()
        .success();
    assert_eq!(done_events(&json.get_output().stdout), [Some(true)]);
}
