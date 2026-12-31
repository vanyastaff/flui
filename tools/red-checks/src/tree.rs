//! The worktree in which the code is broken, so that the checkout never is.

use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use anyhow::{Context as _, Result, ensure};

use crate::scan::Break;
use crate::verdict::Verdict;

/// A worktree of the checkout, with a build directory that stays for the next run.
#[derive(Debug)]
pub struct Tree {
    pub(crate) root: PathBuf,
    /// Held while the tree is in use: a second run waits, where it would judge by the first one's
    /// broken code.
    _lock: File,
}

impl Tree {
    /// The tracked files of the checkout at `root` as they are now, uncommitted changes included,
    /// under its `target/red-checks`.
    ///
    /// # Errors
    ///
    /// Git makes no worktree there, or its lock file cannot be taken.
    pub fn of_checkout(root: &Path) -> Result<Self> {
        let target = root.join("target");
        std::fs::create_dir_all(&target)?;
        let lock = File::create(target.join("red-checks.lock"))?;
        lock.lock().context("the lock of the worktree")?;
        // A commit of the changes that no branch holds; nothing when there are none.
        // It has an author, for a machine that names none.
        let author = ["-c", "user.name=red-checks", "-c", "user.email=red-checks"];
        let changed = git(root, &[&author[..], &["stash", "create"]].concat())?;
        let commit = if changed.is_empty() { "HEAD" } else { &changed };
        let commit = git(root, &["rev-parse", commit])?;
        let tree = target.join("red-checks");
        if tree.join(".git").exists() {
            git(
                &tree,
                &["checkout", "--quiet", "--force", "--detach", &commit],
            )?;
        } else {
            // A worktree whose directory was deleted with `target/` is still registered.
            git(root, &["worktree", "prune"])?;
            let tree = tree
                .to_str()
                .context("a checkout under a path that is not UTF-8")?;
            git(
                root,
                &["worktree", "add", "--quiet", "--detach", tree, &commit],
            )?;
        }
        Ok(Self {
            root: tree,
            _lock: lock,
        })
    }

    /// Runs `tests` of `package` on the code as it is, and answers which binaries hold them.
    ///
    /// # Errors
    ///
    /// The tests do not build, or one fails: then its failure on broken code would say nothing.
    pub fn passes(&self, package: &Path, tests: &[&str]) -> Result<Passed> {
        let filter = filter_of(tests);
        let run = output(self.nextest(package, "run").args(RUN).args(["-E", &filter]))?;
        ensure!(
            run.status.success(),
            "{}: the tests do not pass on the code as it is\n{}",
            package.display(),
            tail(&run)
        );
        let listed = output(self.nextest(package, "list").args(LIST).arg(&filter))?;
        ensure!(
            listed.status.success(),
            "{}: nextest does not list the tests\n{}",
            package.display(),
            tail(&listed)
        );
        Ok(Passed {
            package: package.to_owned(),
            listed: listed_in(&listed),
        })
    }

    /// Breaks the code as `named`, of `passed`'s package, says, runs `test`, and mends the code.
    ///
    /// # Errors
    ///
    /// The break no longer applies, a file cannot be written, or cargo does not start.
    pub fn judge(&self, passed: &Passed, named: &Break, test: &str) -> Result<Verdict> {
        let package = &passed.package;
        let changed = named.file_from_checkout(package);
        let file = self.root.join(&changed);
        let whole =
            std::fs::read_to_string(&file).with_context(|| changed.display().to_string())?;
        std::fs::write(&file, named.apply(&whole)?)?;
        let run = output(
            self.nextest(package, "run")
                .args(RUN)
                .args(SHOWN)
                .args(passed.targets_of(test))
                .args(["-E", &filter_of(&[test])]),
        );
        std::fs::write(&file, whole)?;
        Ok(Verdict::of(&run?, package, &named.site, test))
    }

    pub(crate) fn nextest(&self, package: &Path, command: &str) -> Command {
        let mut nextest = self.cargo(package);
        nextest.args(["nextest", command, "--locked", "--all-features"]);
        nextest
    }

    /// Cargo as every build here runs it, in `package`.
    pub(crate) fn cargo(&self, package: &Path) -> Command {
        let mut cargo = Command::new("cargo");
        cargo
            .current_dir(self.root.join(package))
            // The worktree's build is its own: the checkout's would hold broken code.
            .env_remove("CARGO_TARGET_DIR")
            .env("CARGO_TERM_COLOR", "never")
            // Each break is an edit of a few lines, whatever CI sets for its one build.
            .env("CARGO_INCREMENTAL", "1")
            // An optimized test binary of `flui-interaction` is built anew for 100 seconds where
            // this one takes 20, and its tests run in one.
            .env("CARGO_PROFILE_DEV_OPT_LEVEL", "0")
            // A break may leave an import or a parameter without use.
            .env("CARGO_BUILD_WARNINGS", "allow");
        cargo
    }
}

pub(crate) const RUN: [&str; 7] = [
    "--no-fail-fast",
    // One left out of ordinary runs would pass unrun, and seem to notice nothing.
    "--run-ignored",
    "all",
    "--status-level",
    "fail",
    "--final-status-level",
    "none",
];

/// Shows what a test that passes on broken code says: why it did not look.
pub(crate) const SHOWN: [&str; 2] = ["--success-output", "immediate"];

/// Lists the tests that the filter after it takes.
pub(crate) const LIST: [&str; 5] = ["--run-ignored", "all", "--message-format", "oneline", "-E"];

/// Each test that such a list names: its binary by nextest's id, and its path in that.
pub(crate) fn listed_in(list: &Output) -> Vec<(String, String)> {
    String::from_utf8_lossy(&list.stdout)
        .lines()
        .filter_map(|line| line.split_once(' '))
        .map(|(binary, test)| (binary.to_owned(), test.to_owned()))
        .collect()
}

/// The tests of a package that pass on the code as it is, each with the binary that holds it.
#[derive(Debug)]
pub struct Passed {
    package: PathBuf,
    /// The binary by nextest's id, and the test by its path in it.
    listed: Vec<(String, String)>,
}

impl Passed {
    /// The arguments that build the binaries holding `test` and no other of the package; none,
    /// which builds them all, where one is neither the library's nor a file of `tests/`.
    fn targets_of(&self, test: &str) -> Vec<String> {
        let mut targets = Vec::new();
        for (binary, path) in &self.listed {
            if path.rsplit("::").next() != Some(test) {
                continue;
            }
            match binary.split_once("::") {
                None => targets.push("--lib".to_owned()),
                Some((_, name)) if !name.contains('/') => {
                    targets.push(format!("--test={name}"));
                }
                Some(_) => return Vec::new(),
            }
        }
        targets.sort_unstable();
        targets.dedup();
        targets
    }
}

pub(crate) fn filter_of(tests: &[&str]) -> String {
    format!("test(/(^|::)({})$/)", tests.join("|"))
}

pub(crate) fn output(nextest: &mut Command) -> Result<Output> {
    nextest.output().context("cargo nextest starts")
}

/// The last lines of what a run printed.
pub(crate) fn tail(run: &Output) -> String {
    let said = String::from_utf8_lossy(&run.stderr);
    let lines: Vec<&str> = said.lines().collect();
    lines[lines.len().saturating_sub(40)..].join("\n")
}

fn git(at: &Path, args: &[&str]) -> Result<String> {
    let run = Command::new("git")
        .current_dir(at)
        .args(args)
        .output()
        .context("git starts")?;
    ensure!(
        run.status.success(),
        "git {}: {}",
        args.join(" "),
        String::from_utf8_lossy(&run.stderr)
    );
    Ok(String::from_utf8_lossy(&run.stdout).trim().to_owned())
}
