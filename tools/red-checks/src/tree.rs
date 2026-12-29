//! The worktree in which the code is broken, so that the checkout never is.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use anyhow::{Context as _, Result, ensure};

use crate::scan::Break;
use crate::verdict::Verdict;

/// A worktree of the checkout, with a build directory that stays for the next run.
#[derive(Debug)]
pub struct Tree {
    root: PathBuf,
}

impl Tree {
    /// The tracked files of the checkout at `root` as they are now, uncommitted changes included,
    /// under its `target/red-checks`.
    ///
    /// # Errors
    ///
    /// Git makes no worktree there.
    pub fn of_checkout(root: &Path) -> Result<Self> {
        // A commit of the changes that no branch holds; nothing when there are none.
        // It has an author, for a machine that names none.
        let author = ["-c", "user.name=red-checks", "-c", "user.email=red-checks"];
        let changed = git(root, &[&author[..], &["stash", "create"]].concat())?;
        let commit = if changed.is_empty() { "HEAD" } else { &changed };
        let commit = git(root, &["rev-parse", commit])?;
        let tree = root.join("target").join("red-checks");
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
        Ok(Self { root: tree })
    }

    /// Runs `tests` of `package` on the code as it is.
    ///
    /// # Errors
    ///
    /// The tests do not build, or one fails: then its failure on broken code would say nothing.
    pub fn passes(&self, package: &Path, tests: &[&str]) -> Result<()> {
        let run = self.run(package, tests)?;
        ensure!(
            run.status.success(),
            "{}: the tests do not pass on the code as it is\n{}",
            package.display(),
            tail(&run)
        );
        Ok(())
    }

    /// Breaks the code of `package` as `named` says, runs `test`, and mends the code.
    ///
    /// # Errors
    ///
    /// The break no longer applies, a file cannot be written, or cargo does not start.
    pub fn judge(&self, package: &Path, named: &Break, test: &str) -> Result<Verdict> {
        let file = self.root.join(package).join(&named.file);
        let whole = std::fs::read_to_string(&file)
            .with_context(|| format!("{}", package.join(&named.file).display()))?;
        std::fs::write(&file, named.apply(&whole)?)?;
        let run = self.run(package, &[test]);
        std::fs::write(&file, whole)?;
        Ok(Verdict::of(&run?, package, &named.site, test))
    }

    fn run(&self, package: &Path, tests: &[&str]) -> Result<Output> {
        let filter = format!("test(/(^|::)({})$/)", tests.join("|"));
        Command::new("cargo")
            .current_dir(self.root.join(package))
            // The worktree's build is its own: the checkout's would hold broken code.
            .env_remove("CARGO_TARGET_DIR")
            .env("CARGO_TERM_COLOR", "never")
            // A break may leave an import or a parameter without use.
            .env("CARGO_BUILD_WARNINGS", "allow")
            .args([
                "nextest",
                "run",
                "--locked",
                "--all-features",
                "--no-fail-fast",
            ])
            // One left out of ordinary runs would pass unrun, and seem to notice nothing.
            .args(["--run-ignored", "all"])
            .args(["--status-level", "fail", "--final-status-level", "none"])
            .args(["-E", &filter])
            .output()
            .context("cargo nextest starts")
    }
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
