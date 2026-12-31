//! Of the breaks a checkout names, those a branch wrote are told from those it found.

use std::path::Path;
use std::process::Command;

use red_checks::{Earlier, Sources};

fn git(at: &Path, args: &[&str]) {
    let run = Command::new("git")
        .current_dir(at)
        .args([
            "-c",
            "user.name=a test",
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .output()
        .expect("git starts");
    assert!(run.status.success(), "git {args:?}: {run:?}");
}

/// A test `name` whose break turns `was` into `is`.
fn test(name: &str, was: &str, is: &str) -> String {
    format!(
        "/// Red-check: its answer.\n/// ```diff\n/// src/lib.rs\n/// -{was}\n/// +{is}\n/// ```\n\
         #[test]\nfn {name}() {{}}\n\n"
    )
}

/// A diff rewritten, a test added and a renamed test are the branch's own. A file moved whole, a
/// break carried down its file, and one main wrote after the branch left it are not.
///
/// Red-check: a moved file is read as a new one.
/// ```diff
/// src/earlier.rs
///              let named = if status == "A" {
/// +                Vec::new()
/// +            } else if is_moved {
/// ```
#[test]
fn a_branch_is_asked_for_the_breaks_it_wrote() {
    let checkout = tempfile::tempdir().expect("a scratch directory");
    let root = checkout.path();
    let write = |file: &str, tests: &[String]| {
        std::fs::write(root.join(file), tests.concat()).expect("written");
    };
    std::fs::create_dir(root.join("tests")).expect("made");
    std::fs::write(root.join("Cargo.toml"), "[package]\nname = \"sum\"\n").expect("written");
    write("tests/moved.rs", &[test("carried", "1", "2")]);
    let before = ["kept", "rewritten", "called"].map(|name| test(name, "1", "2"));
    write("tests/edited.rs", &before);
    git(root, &["init", "--quiet", "--initial-branch=main"]);
    git(root, &["add", "."]);
    git(root, &["commit", "--quiet", "--message", "before"]);
    git(root, &["branch", "work"]);
    write("tests/other.rs", &[test("of_main", "1", "2")]);
    git(root, &["add", "."]);
    git(root, &["commit", "--quiet", "--message", "main goes on"]);
    git(root, &["checkout", "--quiet", "work"]);

    git(root, &["mv", "tests/moved.rs", "tests/place.rs"]);
    let after = [
        test("added", "1", "2"),
        test("kept", "1", "2"),
        test("rewritten", "1", "3"),
        test("renamed", "1", "2"),
    ];
    write("tests/edited.rs", &after);

    let earlier = Earlier::at(root, "main").expect("the commit is read");
    let packages = Sources::of_checkout(root).expect("the sources are read");
    let named = packages[0].breaks().expect("the diffs read");
    let (found, wrote): (Vec<_>, Vec<_>) = named
        .iter()
        .partition(|named| earlier.has(&packages[0].package, named));
    let names = |of: Vec<&red_checks::Break>| -> Vec<String> {
        of.iter().map(|named| named.site.function.clone()).collect()
    };
    assert_eq!(names(found), ["kept", "carried"]);
    assert_eq!(names(wrote), ["added", "rewritten", "renamed"]);
}

#[test]
fn a_commit_nobody_knows_is_refused() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    assert!(Earlier::at(&root, "no-such-commit").is_err());
}
