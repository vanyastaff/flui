//! A small package of its own is broken as its tests say, and each test is judged.

use std::path::Path;
use std::process::Command;

use red_checks::{Sources, Tree, Verdict};

/// `sum` with a test of each kind: one that notices its break, one that does not, one whose break
/// does not compile, and two cases of a table, of which the first fails for both.
///
/// A `.txt` file, for in a tracked Rust file these comments would be breaks of this package.
const LIB: &str = include_str!("fixtures/sum.rs.txt");

fn git(at: &Path, args: &[&str]) {
    let run = Command::new("git")
        .current_dir(at)
        .args([
            "-c",
            "user.name=a test",
            "-c",
            "user.email=test@example.invalid",
        ])
        .args(args)
        .output()
        .expect("git starts");
    assert!(run.status.success(), "git {args:?}: {run:?}");
}

#[test]
fn each_test_is_judged_by_its_break_and_the_checkout_stays_whole() {
    let checkout = tempfile::tempdir().expect("a scratch directory");
    let root = checkout.path();
    std::fs::create_dir(root.join("src")).expect("made");
    let committed = LIB.replace("sum(1, 2), 3", "sum(1, 0), 1");
    assert_ne!(committed, LIB);
    std::fs::write(root.join("src/lib.rs"), committed).expect("written");
    let manifest = "[package]\nname = \"sum\"\nversion = \"0.1.0\"\nedition = \"2024\"\n";
    std::fs::write(root.join("Cargo.toml"), manifest).expect("written");
    let lock = "version = 4\n\n[[package]]\nname = \"sum\"\nversion = \"0.1.0\"\n";
    std::fs::write(root.join("Cargo.lock"), lock).expect("written");
    std::fs::write(root.join(".gitignore"), "target\n").expect("written");
    git(root, &["init", "--quiet"]);
    git(root, &["add", "."]);
    git(
        root,
        &["commit", "--quiet", "--no-gpg-sign", "--message", "sum"],
    );

    // Not committed yet: a run judges the code as it stands.
    std::fs::write(root.join("src/lib.rs"), LIB).expect("written");

    let packages = Sources::of_checkout(root).expect("the sources are read");
    let [sources] = packages.as_slice() else {
        panic!("one package: {packages:?}");
    };
    let tree = Tree::of_checkout(root).expect("a worktree");
    let passed = tree
        .passes(&sources.package, &["notices", "table"])
        .expect("the code as it is passes");
    let judged: Vec<(String, Verdict)> = sources
        .breaks()
        .expect("the diffs read")
        .into_iter()
        .map(|named| {
            let test = sources.test_of(&named.site).expect("a test runs it");
            let verdict = tree.judge(&passed, &named, &test).expect("a run");
            (named.site.function, verdict)
        })
        .collect();

    let [notices, too_little, no_build, first, second] = judged.as_slice() else {
        panic!("five breaks: {judged:?}");
    };
    assert_eq!(notices, &("notices".to_owned(), Verdict::Noticed));
    assert_eq!(
        too_little,
        &("holds_too_little".to_owned(), Verdict::Unnoticed)
    );
    assert!(
        matches!(&no_build.1, Verdict::DoesNotBuild(said) if said.contains("error")),
        "{no_build:?}"
    );
    assert_eq!(first, &("first_case".to_owned(), Verdict::Noticed));
    assert_eq!(
        second,
        &("second_case".to_owned(), Verdict::NoticedElsewhere)
    );
    let proofs: Vec<bool> = judged
        .iter()
        .map(|(_, verdict)| verdict.is_proof())
        .collect();
    assert_eq!(proofs, [true, false, false, true, true]);

    let whole = std::fs::read_to_string(root.join("src/lib.rs")).expect("read");
    assert_eq!(whole, LIB, "the checkout is never broken");

    let lock = std::fs::File::open(root.join("target/red-checks.lock")).expect("the lock");
    assert!(
        lock.try_lock().is_err(),
        "another run waits for this one's tree"
    );
    drop(tree);

    // The next run, from the worktree the last one left.
    Tree::of_checkout(root)
        .and_then(|tree| tree.passes(&sources.package, &["notices"]))
        .expect("the worktree is whole again");
}
