//! A small package of its own is broken as its tests say, and each test is judged.

use std::path::Path;
use std::process::Command;

use red_checks::{Sources, Tree, Verdict};

/// `sum` with a test of each kind: one that notices its break, one that does not, one whose break
/// does not compile, and two cases of a table, of which the first fails for both.
const LIB: &str = r"
pub fn sum(a: u32, b: u32) -> u32 {
    let first = a;
    first + b
}

#[cfg(test)]
mod tests {
    use super::sum;

    /// Red-check: leave the second out.
    /// ```diff
    /// src/lib.rs
    /// -    first + b
    /// +    first
    /// ```
    #[test]
    fn notices() {
        assert_eq!(sum(1, 2), 3);
    }

    /// Red-check: leave the second out.
    /// ```diff
    /// src/lib.rs
    /// -    first + b
    /// +    first
    /// ```
    #[test]
    fn holds_too_little() {
        assert_eq!(sum(1, 0), 1);
    }

    /// Red-check: leave the first out.
    /// ```diff
    /// src/lib.rs
    /// -    let first = a;
    /// ```
    #[test]
    fn breaks_the_build() {
        assert_eq!(sum(1, 0), 1);
    }

    /// Red-check: leave the second out.
    /// ```diff
    /// src/lib.rs
    /// -    first + b
    /// +    first
    /// ```
    fn first_case() {
        assert_eq!(sum(0, 2), 2);
    }

    /// Red-check: leave the second out.
    /// ```diff
    /// src/lib.rs
    /// -    first + b
    /// +    first
    /// ```
    fn second_case() {
        assert_eq!(sum(0, 3), 3);
    }

    #[test]
    fn table() {
        for case in [first_case, second_case] {
            case();
        }
    }
}
";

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
    std::fs::write(root.join("src/lib.rs"), LIB).expect("written");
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

    let packages = Sources::of_checkout(root).expect("the sources are read");
    let [sources] = packages.as_slice() else {
        panic!("one package: {packages:?}");
    };
    let tree = Tree::of_checkout(root).expect("a worktree");
    tree.passes(&sources.package, &["notices", "table"])
        .expect("the code as it is passes");
    let judged: Vec<(String, Verdict)> = sources
        .breaks()
        .expect("the diffs read")
        .into_iter()
        .map(|named| {
            let test = sources.test_of(&named.site).expect("a test runs it");
            let verdict = tree.judge(&sources.package, &named, &test).expect("a run");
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

    // The next run, from the worktree the last one left.
    Tree::of_checkout(root)
        .and_then(|tree| tree.passes(&sources.package, &["notices"]))
        .expect("the worktree is whole again");
}
