//! Integration tests for `flui skills sync` and the check `flui analyze` makes of its copies:
//! an application whose path dependencies ship skills, resolved by `cargo metadata` with no
//! registry.

use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use assert_cmd::Command;
use assert_cmd::cargo::cargo_bin_cmd;
use predicates::prelude::*;
use tempfile::TempDir;

fn flui() -> Command {
    cargo_bin_cmd!("flui")
}

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().expect("a parent")).expect("a directory");
    fs::write(path, text).expect("a file");
}

/// A package `name` at `version` in `root/name`, shipping `skills/<dir>/SKILL.md` for each
/// skill named.
fn package(root: &Path, name: &str, version: &str, skills: &[&str]) {
    write(
        &root.join(name).join("Cargo.toml"),
        &format!("[package]\nname = \"{name}\"\nversion = \"{version}\"\nedition = \"2021\"\n"),
    );
    write(&root.join(name).join("src/lib.rs"), "");
    for skill in skills {
        write(
            &root.join(name).join("skills").join(skill).join("SKILL.md"),
            &format!(
                "---\nname: {skill}\ndescription: Use {name}. Use when asked.\n---\n# {skill}\n"
            ),
        );
    }
}

/// The application in `root/app`, depending on each package of `dependencies` by path. Its
/// library names each one, so cargo's `unused_dependencies` lint, which clippy under
/// `build.warnings = "deny"` turns into a failure, finds none unused.
fn app(root: &Path, dependencies: &[&str]) {
    let mut manifest = String::from(
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[workspace]\n\n\
         [dependencies]\n",
    );
    let mut library = String::new();
    for dependency in dependencies {
        writeln!(manifest, "{dependency} = {{ path = \"../{dependency}\" }}").expect("a String");
        writeln!(library, "use {} as _;", dependency.replace('-', "_")).expect("a String");
    }
    write(&root.join("app/Cargo.toml"), &manifest);
    write(&root.join("app/src/lib.rs"), &library);
}

/// A FLUI package's skills are copied where the application's agent reads them, one not named
/// after the package under `<package>-<skill>` with its `name` to match; a package that is not
/// a FLUI package is left out; the application's own skill is left alone; a version change is
/// an out-of-date copy that `flui analyze` refuses and the next sync refreshes; a dependency
/// dropped takes its copies with it.
#[test]
fn the_skills_of_flui_dependencies_reach_the_app_and_follow_their_versions() {
    let root = TempDir::new().expect("temp dir");
    package(root.path(), "flui-demo", "0.1.0", &["flui-demo", "forms"]);
    write(
        &root.path().join("flui-demo/skills/forms/reference.md"),
        "# Fields\n",
    );
    package(root.path(), "plain", "0.1.0", &["plain"]);
    // A package named otherwise is FLUI's when it depends on `flui-sdk`.
    package(root.path(), "flui-sdk", "0.1.0", &[]);
    package(root.path(), "widgets", "0.1.0", &["tables"]);
    let widgets = root.path().join("widgets/Cargo.toml");
    let manifest = fs::read_to_string(&widgets).expect("a manifest");
    write(
        &widgets,
        &format!("{manifest}\n[dependencies]\nflui-sdk = {{ path = \"../flui-sdk\" }}\n"),
    );
    app(root.path(), &["flui-demo", "plain", "widgets"]);
    let app_dir = root.path().join("app");
    let skills = app_dir.join(".agents/skills");
    write(
        &skills.join("mine/SKILL.md"),
        "---\nname: mine\ndescription: The app's own.\n---\n",
    );

    flui()
        .current_dir(&app_dir)
        .args(["--json", "skills", "sync"])
        .assert()
        .success()
        .stdout(predicate::str::contains(r#""event":"skills.copied""#))
        .stdout(predicate::str::contains(r#""ok":true"#));
    let own = fs::read_to_string(skills.join("flui-demo/SKILL.md")).expect("the package's skill");
    assert!(own.starts_with("---\nname: flui-demo\n"), "{own}");
    let forms =
        fs::read_to_string(skills.join("flui-demo-forms/SKILL.md")).expect("a renamed skill");
    assert!(forms.starts_with("---\nname: flui-demo-forms\n"), "{forms}");
    assert_eq!(
        fs::read_to_string(skills.join("flui-demo-forms/reference.md")).expect("a skill's file"),
        "# Fields\n"
    );
    assert_eq!(
        fs::read_to_string(skills.join("flui-demo/.flui-dependency")).expect("the marker"),
        "flui-demo 0.1.0\n"
    );
    let tables = fs::read_to_string(skills.join("widgets-tables/SKILL.md")).expect("a skill");
    assert!(
        tables.starts_with("---\nname: widgets-tables\n"),
        "{tables}"
    );
    assert!(
        !skills.join("plain").exists(),
        "a package that is not FLUI's"
    );
    assert!(
        !skills.join("plain-plain").exists(),
        "a package that is not FLUI's"
    );
    flui()
        .args(["analyze", "--skills"])
        .arg(&skills)
        .assert()
        .success();

    package(root.path(), "flui-demo", "0.2.0", &["flui-demo", "forms"]);
    fs::remove_file(root.path().join("flui-demo/skills/forms/reference.md")).expect("dropped");
    flui()
        .current_dir(&app_dir)
        .args(["--json", "analyze"])
        .assert()
        .failure()
        .stdout(predicate::str::contains(
            "was copied from flui-demo 0.1.0 and differs from flui-demo 0.2.0",
        ));
    flui()
        .current_dir(&app_dir)
        .args(["skills", "sync"])
        .assert()
        .success();
    assert_eq!(
        fs::read_to_string(skills.join("flui-demo/.flui-dependency")).expect("the marker"),
        "flui-demo 0.2.0\n"
    );
    assert!(
        !skills.join("flui-demo-forms/reference.md").exists(),
        "a file the new version dropped"
    );
    flui()
        .current_dir(&app_dir)
        .args(["--json", "analyze"])
        .assert()
        .success();

    app(root.path(), &["plain", "widgets"]);
    flui()
        .current_dir(&app_dir)
        .args(["--json", "analyze"])
        .assert()
        .failure()
        .stdout(predicate::str::contains(
            "was copied from flui-demo 0.2.0, which the application no longer depends on",
        ));
    flui()
        .current_dir(&app_dir)
        .args(["--json", "skills", "sync"])
        .assert()
        .success()
        .stdout(predicate::str::contains(r#""event":"skills.removed""#));
    assert!(!skills.join("flui-demo").exists());
    assert!(!skills.join("flui-demo-forms").exists());
    assert!(
        skills.join("mine/SKILL.md").is_file(),
        "the app's own skill"
    );
}

/// A directory the application's own skill holds is not replaced by a dependency's copy, and
/// the sync says so.
#[test]
fn the_apps_own_skill_keeps_its_directory() {
    let root = TempDir::new().expect("temp dir");
    package(root.path(), "flui-demo", "0.1.0", &["flui-demo"]);
    app(root.path(), &["flui-demo"]);
    let app_dir = root.path().join("app");
    let own = "---\nname: flui-demo\ndescription: The app's own.\n---\n";
    write(&app_dir.join(".agents/skills/flui-demo/SKILL.md"), own);
    flui()
        .current_dir(&app_dir)
        .args(["--json", "skills", "sync"])
        .assert()
        .failure()
        .stdout(predicate::str::contains("is the application's own skill"));
    assert_eq!(
        fs::read_to_string(app_dir.join(".agents/skills/flui-demo/SKILL.md")).expect("kept"),
        own
    );
}

/// Two skills that would take one directory: the first, by package name, is copied and the
/// second is refused.
#[test]
fn two_skills_for_one_directory_copy_the_first() {
    let root = TempDir::new().expect("temp dir");
    package(root.path(), "flui-demo", "0.1.0", &["forms"]);
    package(
        root.path(),
        "flui-demo-forms",
        "0.1.0",
        &["flui-demo-forms"],
    );
    app(root.path(), &["flui-demo", "flui-demo-forms"]);
    let app_dir = root.path().join("app");
    flui()
        .current_dir(&app_dir)
        .args(["--json", "skills", "sync"])
        .assert()
        .failure()
        .stdout(predicate::str::contains(
            "would be copied to `flui-demo-forms`, which flui-demo 0.1.0",
        ));
    assert_eq!(
        fs::read_to_string(app_dir.join(".agents/skills/flui-demo-forms/.flui-dependency"))
            .expect("the first"),
        "flui-demo 0.1.0\n"
    );
}
