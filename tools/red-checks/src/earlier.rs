//! The breaks an earlier commit named, to tell which ones a change wrote.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context as _, Result, ensure};

use crate::scan::Break;

/// What the files that changed since a commit named there.
#[derive(Debug)]
pub struct Earlier {
    /// Each changed file, from the root of the checkout, with the breaks it held under its name of
    /// that time.
    changed: Vec<(PathBuf, Vec<Break>)>,
}

impl Earlier {
    /// Reads the checkout at `root` as it was where its branch left `commit`.
    ///
    /// # Errors
    ///
    /// Git does not know the commit, or shares no history with it.
    pub fn at(root: &Path, commit: &str) -> Result<Self> {
        let base = git(root, ["merge-base", "HEAD", commit])?;
        let base = base.trim();
        let listed = git(
            root,
            ["diff", "--name-status", "-z", "-M", base, "--", "*.rs"],
        )?;
        let mut fields = listed.split_terminator('\0');
        let mut changed = Vec::new();
        while let Some(status) = fields.next() {
            let old = fields.next().context("a status without its file")?;
            let is_moved = status.starts_with(['R', 'C']);
            let now = if is_moved {
                fields.next().context("a moved file without its new name")?
            } else {
                old
            };
            let named = if status == "A" {
                Vec::new()
            } else {
                let text = git(root, ["show", &format!("{base}:{old}")])?;
                // A comment that this version cannot read is as good as one that was not there.
                Break::all_in(Path::new(old), &text).unwrap_or_default()
            };
            changed.push((PathBuf::from(now), named));
        }
        Ok(Self { changed })
    }

    /// Whether `named`, of the package at `package`, stood in its file already: the same function
    /// with the same diff.
    #[must_use]
    pub fn has(&self, package: &Path, named: &Break) -> bool {
        let file = package.join(&named.site.file);
        let changed = self.changed.iter().find(|(now, _)| *now == file);
        changed.is_none_or(|(_, before)| before.iter().any(|old| old.is_the_break_of(named)))
    }
}

fn git<const N: usize>(root: &Path, args: [&str; N]) -> Result<String> {
    let output = Command::new("git")
        .current_dir(root)
        .args(args.map(OsStr::new))
        .output()
        .context("git runs")?;
    ensure!(
        output.status.success(),
        "git {}: {}",
        args[0],
        String::from_utf8_lossy(&output.stderr).trim()
    );
    String::from_utf8(output.stdout).context("git answers in UTF-8")
}
